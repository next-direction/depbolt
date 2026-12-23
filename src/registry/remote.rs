use std::collections::BTreeMap;
use std::env::consts::{ARCH, OS};
use std::io;
use std::num::NonZeroUsize;

use url::Url;

use super::index::{IndexedRelease, PackageIndex};
use super::{
    IndexId, PackageId, PackageMetadata, QualifiedPackageName, Release, ReleaseSource, ZotClient,
};
use crate::manifest::features::{Feature, Request, Spec};
use crate::sources;

// Keep one trust snapshot per registry for this resolution, including transitive edges.
pub(crate) fn loader(
    cache: Option<&std::path::Path>,
) -> impl Fn(&str, &QualifiedPackageName) -> io::Result<PackageIndex> {
    use std::cell::RefCell;
    use std::collections::btree_map::Entry;
    let clients = RefCell::new(BTreeMap::new());

    move |url, name| {
        let mut clients = clients.borrow_mut();
        let client = match clients.entry(url.to_owned()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let root = cache
                    .map(std::path::Path::to_owned)
                    .or_else(sources::cache_root)
                    .ok_or_else(|| {
                        io::Error::other("no absolute XDG_CACHE_HOME or HOME for registry cache")
                    })?;
                entry.insert(
                    ZotClient::new(url)?
                        .with_cache(root.join("registry-v1"))
                        .with_trust()?,
                )
            }
        };

        client.package_index(name, NonZeroUsize::new(100).expect("positive page size"))
    }
}

pub(crate) fn metadata(url: Url, index: PackageIndex) -> io::Result<PackageMetadata> {
    let id = PackageId {
        name: index.name().to_string(),
        index: IndexId::Remote(url),
    };
    let native = format!("{OS}-{ARCH}");
    let mut versions = BTreeMap::new();

    for (version, item) in index.available() {
        versions.insert(version.clone(), release(item, &native)?);
    }

    Ok(PackageMetadata { id, versions })
}

fn release(item: &IndexedRelease, native: &str) -> io::Result<Release> {
    let data = &item.metadata;

    if !data.target.is_empty() && !matches!(native, "linux-x86_64" | "linux-aarch64") {
        return Err(io::Error::other(format!(
            "unsupported native platform {native}"
        )));
    }

    let mut features = Spec::default();

    for (name, value) in &data.features {
        features.definitions.insert(
            name.clone(),
            Feature {
                default: value.default,
                dependencies: value.dependencies.iter().map(ToString::to_string).collect(),
                options: BTreeMap::new(),
            },
        );
    }

    let mut dependencies = BTreeMap::new();
    let mut registries = BTreeMap::new();

    for (name, edge) in data
        .dependencies
        .iter()
        .chain(data.target.get("linux").into_iter().flatten())
        .chain(data.target.get(native).into_iter().flatten())
    {
        let name = name.to_string();

        if let Some(url) = &edge.registry {
            registries.insert(name.clone(), url.clone());
        }

        if edge.optional {
            features.optional.insert(name.clone());
        }

        if !edge.features.is_empty()
            || !edge.default_features
            || edge.linkage == crate::manifest::Linkage::Shared
        {
            features.requests.insert(
                name.clone(),
                Request {
                    names: edge.features.clone(),
                    defaults: edge.default_features,
                    linkage: edge.linkage,
                },
            );
        }

        dependencies.insert(name, edge.version.clone());
    }

    Ok(Release {
        features,
        inactive: BTreeMap::new(),
        plan: Default::default(),
        source: ReleaseSource::Zot {
            manifest_digest: item.manifest_digest.clone(),
            archive_digest: item.archive_digest.clone(),
        },
        registries,
        dependencies,
    })
}
