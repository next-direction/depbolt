use super::*;
use serde_json::Value;

struct Fixture {
    manifest: String,
    archive: Option<String>,
    config: String,
}

impl Fixture {
    fn entry(&self) -> IndexEntry<'_> {
        IndexEntry {
            manifest_digest: &self.manifest,
            archive_digest: self.archive.as_deref(),
            config: self.config.as_bytes(),
        }
    }
}

fn fixtures() -> [Fixture; 6] {
    let entries: [Value; 6] =
        serde_json::from_str(include_str!("../../../docs/examples/remote-index.json"))
            .expect("six test entries");
    entries.map(|item| Fixture {
        manifest: item["manifest-digest"]
            .as_str()
            .expect("manifest digest")
            .to_owned(),
        archive: item["archive-digest"].as_str().map(str::to_owned),
        config: item["config"].to_string(),
    })
}

fn read(entries: &[IndexEntry<'_>]) -> io::Result<PackageIndex> {
    let name = "next-direction/demo-core".parse().expect("valid name");
    PackageIndex::read(&name, entries.iter().copied())
}

fn permutations<T>(items: &mut [T], start: usize, check: &mut impl FnMut(&[T])) {
    if start == items.len() {
        check(items);
        return;
    }

    for next in start..items.len() {
        items.swap(start, next);
        permutations(items, start + 1, check);
        items.swap(start, next);
    }
}

#[test]
fn same_candidates_in_all_120_orders_of_the_five_demo_core_entries() {
    let [old, new, _, yank, undo, other] = fixtures();
    let mut entries = [&old, &new, &yank, &undo, &other].map(Fixture::entry);
    let mut count = 0;
    permutations(&mut entries, 0, &mut |order| {
        let index = read(order).expect("valid package");
        assert_eq!(index.name().to_string(), "next-direction/demo-core");
        assert_eq!(index.status(&Version::new(0, 1, 0)), Some(Status::Yanked));
        assert_eq!(
            index.status(&Version::new(0, 1, 1)),
            Some(Status::Available)
        );
        let mut available = index.available();
        let (version, release) = available.next().expect("one candidate");
        assert_eq!(version, &Version::new(0, 1, 1));
        assert_eq!(release.metadata.dependencies.len(), 2);
        assert_eq!(release.manifest_digest, new.manifest);
        assert_eq!(Some(&release.archive_digest), new.archive.as_ref());
        assert!(available.next().is_none());
        count += 1;
    });
    assert_eq!(count, 120);
}

#[test]
fn retries_are_idempotent_and_unyank_can_arrive_first() {
    let [old, new, _, yank, undo, _] = fixtures();
    let entries = [&new, &undo, &old, &old, &undo, &yank, &yank].map(Fixture::entry);
    let index = read(&entries).expect("valid retries");
    let versions: Vec<_> = index
        .available()
        .map(|(version, _)| version.to_string())
        .collect();
    assert_eq!(versions, ["0.1.0", "0.1.1"]);
}

#[test]
fn a_second_manifest_blocks_only_its_version_even_after_unyank() {
    let [old, new, _, yank, undo, _] = fixtures();
    let second = format!("sha256:{}", "9".repeat(64));
    let conflict = IndexEntry {
        manifest_digest: &second,
        ..old.entry()
    };
    let mut entries = [
        old.entry(),
        conflict,
        new.entry(),
        yank.entry(),
        undo.entry(),
    ];
    permutations(&mut entries, 0, &mut |order| {
        let index = read(order).expect("conflicts are scoped to a version");
        assert_eq!(index.status(&Version::new(0, 1, 0)), Some(Status::Conflict));
        assert_eq!(index.available().count(), 1);
        assert_eq!(
            index.status(&Version::new(0, 1, 1)),
            Some(Status::Available)
        );
    });
    let index = read(&[old.entry(), conflict, yank.entry()]).expect("conflict with active yank");
    assert_eq!(index.status(&Version::new(0, 1, 0)), Some(Status::Conflict));
    assert!(index.available().next().is_none());
}

#[test]
fn withdrawals_without_releases_never_create_candidates() {
    let [_, _, _, yank, undo, _] = fixtures();

    for entries in [vec![], vec![yank.entry()], vec![undo.entry()]] {
        let index = read(&entries).expect("incomplete event set");
        assert_eq!(index.status(&Version::new(0, 1, 0)), None);
        assert!(index.available().next().is_none());
    }
}

#[test]
fn unyank_is_scoped_to_its_version() {
    let [old, new, _, yank, mut undo, _] = fixtures();
    undo.config = undo.config.replace("0.1.0", "0.1.1");
    let index =
        read(&[old.entry(), new.entry(), yank.entry(), undo.entry()]).expect("two versions");
    assert_eq!(index.status(&Version::new(0, 1, 0)), Some(Status::Yanked));
    assert_eq!(
        index.status(&Version::new(0, 1, 1)),
        Some(Status::Available)
    );
}

#[test]
fn invalid_entries_fail_the_entire_read() {
    let [old, new, foreign, yank, _, _] = fixtures();
    let uppercase = format!("sha256:{}", "A".repeat(64));

    for invalid in [
        foreign.entry(),
        IndexEntry {
            manifest_digest: "sha256:123",
            ..new.entry()
        },
        IndexEntry {
            archive_digest: Some(&uppercase),
            ..new.entry()
        },
        IndexEntry {
            archive_digest: None,
            ..new.entry()
        },
        IndexEntry {
            archive_digest: old.archive.as_deref(),
            ..yank.entry()
        },
        IndexEntry {
            archive_digest: new.archive.as_deref(),
            ..old.entry()
        },
        IndexEntry {
            config: new.config.as_bytes(),
            ..old.entry()
        },
        IndexEntry {
            config: b"bad JSON",
            ..new.entry()
        },
    ] {
        let error = read(&[old.entry(), invalid]).expect_err("no partial result");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
