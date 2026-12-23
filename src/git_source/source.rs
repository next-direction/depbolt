use std::borrow::Cow;
use std::fmt::Write as _;
use std::io;
use std::path::{Component, Path, PathBuf};

use url::Url;

#[derive(Debug)]
pub(crate) enum GitSource<'a> {
    Local(Cow<'a, Path>),
    Https(&'a str),
}

impl<'a> GitSource<'a> {
    /// Classifies a manifest location without accessing the repository or the network.
    pub(crate) fn parse(project_root: &Path, location: &'a str) -> io::Result<Self> {
        if let Some((scheme, _)) = location.split_once("://")
            && scheme.eq_ignore_ascii_case("https")
        {
            return Self::parse_https(location);
        }

        let path = Path::new(location);
        let first_segment = location.split('/').next().unwrap_or_default();
        if path.is_absolute() || first_segment.contains(':') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a relative repository path or a supported HTTPS URL",
            ));
        }

        // The source may be gone. Resolve . and .. without consulting its filesystem.
        let mut source = project_root.to_owned();
        for component in path.components() {
            match component {
                Component::ParentDir => {
                    source.pop();
                }
                Component::Normal(segment) => source.push(segment),
                _ => {}
            }
        }
        Ok(Self::Local(Cow::Owned(source)))
    }

    pub(crate) fn parse_https(location: &'a str) -> io::Result<Self> {
        let (_, rest) = location
            .split_once("://")
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "expected an HTTPS URL"))?;
        validate_https(location, rest)?;
        Ok(Self::Https(location))
    }

    /// Interprets an exact child requirement in the original repository's source context.
    pub(crate) fn parse_dependency<'request>(
        &self,
        location: &'request str,
    ) -> io::Result<GitSource<'request>> {
        match self {
            Self::Local(path) => GitSource::parse(path, location),
            Self::Https(_) => GitSource::parse_https(location).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("an HTTPS package may only require HTTPS sources: {error}"),
                )
            }),
        }
    }

    /// Expresses the source identity as an HTTPS URL or a normalized root-relative path.
    pub(crate) fn relative_location(&self, root: &Path) -> io::Result<String> {
        let target = match self {
            Self::Local(target) => target,
            Self::Https(url) => return Ok((*url).to_owned()),
        };
        let common = root
            .components()
            .zip(target.components())
            .take_while(|(left, right)| left == right)
            .count();
        let mut relative = PathBuf::new();
        for _ in root.components().skip(common) {
            relative.push("..");
        }
        for component in target.components().skip(common) {
            relative.push(component);
        }
        if relative.as_os_str().is_empty() {
            relative.push(".");
        }
        let location = relative.to_str().ok_or_else(|| {
            io::Error::other("local source path is not representable in a lockfile")
        })?;
        if location
            .split('/')
            .next()
            .is_some_and(|segment| segment.contains(':'))
        {
            return Ok(format!("./{location}"));
        }
        Ok(location.to_owned())
    }

    pub(crate) fn cache_entry(&self, cache_root: &Path) -> PathBuf {
        let (namespace, identity) = match self {
            Self::Local(path) => ("local-v1", path.as_os_str().as_encoded_bytes()),
            Self::Https(url) => ("https-v1", url.as_bytes()),
        };
        let mut entry = cache_root.join(namespace);
        // Keep the existing reversible encoding and filesystem component size limit.
        for chunk in identity.chunks(100) {
            let mut component = String::with_capacity(chunk.len() * 2);
            for byte in chunk {
                write!(component, "{byte:02x}").expect("writing to String cannot fail");
            }
            entry.push(component);
        }
        entry
    }
}

fn validate_https(location: &str, rest: &str) -> io::Result<()> {
    let invalid = |reason| io::Error::new(io::ErrorKind::InvalidInput, reason);
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty()
        || location.contains('\\')
        || location
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(invalid(
            "expected an HTTPS URL with a host and repository path",
        ));
    }
    let url = Url::parse(location).map_err(|_| invalid("invalid HTTPS repository URL"))?;
    if authority.contains('@') || url.query().is_some() || url.fragment().is_some() {
        return Err(invalid(
            "HTTPS repository URLs must omit credentials, query, and fragment",
        ));
    }
    if !url.has_host() || url.path().trim_matches('/').is_empty() {
        return Err(invalid(
            "expected an HTTPS URL with a host and repository path",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_project_relative_paths_without_changing_existing_cache_keys() {
        let cache = Path::new("/cache");
        let source = GitSource::parse(Path::new("/work/app"), "../libs/./core").unwrap();
        let alias = GitSource::parse(Path::new("/work/tools"), "../libs/core").unwrap();
        assert!(matches!(&source, GitSource::Local(path) if path == Path::new("/work/libs/core")));
        assert_eq!(source.cache_entry(cache), alias.cache_entry(cache));
        assert_eq!(
            source.cache_entry(cache),
            cache.join("local-v1/2f776f726b2f6c6962732f636f7265")
        );
    }

    #[test]
    fn keys_https_entries_on_the_original_url_across_projects() {
        let cache = Path::new("/cache");
        let url = "https://example.org/libs/core.git";
        let first = GitSource::parse(Path::new("/work/app"), url).unwrap();
        let second = GitSource::parse(Path::new("/work/tools"), url).unwrap();
        let key = first.cache_entry(cache);
        assert!(matches!(first, GitSource::Https(text) if text == url));
        assert!(key.starts_with(cache.join("https-v1")));
        assert_eq!(key, second.cache_entry(cache));

        for spelling in [
            "https://example.org/libs/core",
            "https://EXAMPLE.org/libs/core.git",
            "https://example.org:443/libs/core.git",
        ] {
            let other = GitSource::parse(Path::new("/work/app"), spelling).unwrap();
            assert_ne!(key, other.cache_entry(cache), "{spelling}");
        }

        let same_bytes = GitSource::Local(Path::new(url).into());
        assert_ne!(key, same_bytes.cache_entry(cache));
    }

    #[test]
    fn rejects_unsupported_sources_and_incomplete_or_disallowed_urls() {
        for location in [
            "/absolute/core",
            "file:///work/core",
            "http://example.org/core",
            "ssh://example.org/core",
            "git@example.org:core",
            "https:///example.org/core",
            "https://example.org/",
            "https://example.org:invalid/core",
            "https://example.org/libs/..",
            "https://user:placeholder@example.org/core",
            "https://@example.org/core",
            "https://example.org/core?key=placeholder",
            "https://example.org/core#tag",
            "https://example.org/core repo",
            "https://example.org\\core",
        ] {
            let error = GitSource::parse(Path::new("/work/app"), location).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{location}");
        }
    }
}
