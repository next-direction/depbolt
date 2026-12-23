use std::io;
use url::Url;

pub(crate) fn registry_url(input: &str) -> io::Result<Url> {
    let url =
        Url::parse(input).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;

    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.as_str() != input
        || !url.path().strip_prefix('/').is_some_and(valid_prefix)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a canonical HTTPS registry URL with a repository prefix",
        ));
    }

    Ok(url)
}

pub(crate) fn valid_prefix(prefix: &str) -> bool {
    prefix.split('/').all(repository_segment)
}

fn repository_segment(segment: &str) -> bool {
    let mut bytes = segment.bytes().peekable();
    let mut needs_word = true;

    while let Some(byte) = bytes.next() {
        if byte.is_ascii_lowercase() || byte.is_ascii_digit() {
            needs_word = false;
            continue;
        }

        if needs_word {
            return false;
        }

        match byte {
            b'.' => {}
            b'_' => {
                bytes.next_if_eq(&b'_');
            }
            b'-' => while bytes.next_if_eq(&b'-').is_some() {},
            _ => return false,
        }

        needs_word = true;
    }

    !needs_word
}
