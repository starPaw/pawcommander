//! Admission checks run on a worker. Reserve whole target directories because
//! Keep Both, merge and staging can choose names after the transfer starts.
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

type Identity = (u64, u64);
const MAX_ROOTS: usize = 256;

#[derive(Default)]
pub(super) struct Resources {
    paths: Vec<(PathBuf, bool)>,
    servers: HashSet<String>,
}

impl Resources {
    pub(super) fn local(&mut self, path: &Path, write: bool) -> Option<()> {
        if self.paths.len() == MAX_ROOTS
            || !path.is_absolute()
            || path.components().any(|part| part == Component::ParentDir)
        {
            return None;
        }
        self.paths.push((path.to_owned(), write));
        Some(())
    }

    pub(super) fn server(&mut self, host: &str) -> Option<()> {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() || self.servers.len() == MAX_ROOTS {
            return None;
        }
        // Reserve a host across all users, ports, credentials and jump routes.
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let key = host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.to_canonical().to_string())
            .unwrap_or_else(|_| host.to_owned());
        self.servers.insert(key);
        Some(())
    }

    pub(super) fn independent(&self, other: &Self) -> bool {
        if !self.servers.is_disjoint(&other.servers) {
            return false;
        }
        let (Some(a), Some(b)) = (self.inspect(), other.inspect()) else {
            return false;
        };
        a.compatible(&b) && b.compatible(&a)
    }

    fn inspect(&self) -> Option<Tree> {
        let mut tree = Tree::default();
        for (path, write) in &self.paths {
            let item = fs::symlink_metadata(path).ok()?;
            if !item.is_dir() && !item.is_file() {
                return None;
            }
            let root = (item.dev(), item.ino());
            tree.roots.insert(root);
            if *write {
                tree.writers.insert(root);
            }
            // Compare identities, not path strings. Also include the spelling
            // used to reach a link so moving a containing folder is exclusive.
            let real = fs::canonicalize(path).ok()?;
            let resolved = fs::metadata(&real).ok()?;
            if root != (resolved.dev(), resolved.ino()) {
                return None;
            }
            for ancestor in path.ancestors().chain(real.ancestors()) {
                for metadata in [
                    fs::symlink_metadata(ancestor).ok()?,
                    fs::metadata(ancestor).ok()?,
                ] {
                    let id = (metadata.dev(), metadata.ino());
                    tree.ancestors.insert(id);
                    if *write {
                        tree.write_ancestors.insert(id);
                    }
                }
            }
        }
        Some(tree)
    }
}

#[derive(Default)]
struct Tree {
    roots: HashSet<Identity>,
    writers: HashSet<Identity>,
    ancestors: HashSet<Identity>,
    write_ancestors: HashSet<Identity>,
}

impl Tree {
    fn compatible(&self, other: &Self) -> bool {
        self.writers.is_disjoint(&other.ancestors) && self.roots.is_disjoint(&other.write_ancestors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn one(path: &Path, write: bool) -> Resources {
        let mut result = Resources::default();
        result.local(path, write).unwrap();
        result
    }

    #[test]
    fn parallel_reservations_cover_ancestors_and_aliases() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let a = base.join("a");
        let b = base.join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let file = a.join("read.txt");
        fs::write(&file, b"one").unwrap();
        let mut first = one(&file, false);
        first.local(&b, true).unwrap();
        assert!(first.independent(&one(&a, false)));
        assert!(first.independent(&one(&file, false)));
        assert!(!first.independent(&one(&a, true)));
        assert!(!one(&file, true).independent(&first));
        assert!(!first.independent(&one(&b, false)));
        assert!(!first.independent(&one(base, false)));
        assert!(!one(base, true).independent(&first));
        assert!(!first.independent(&one(&a.join("unknown"), true)));
        fs::hard_link(&file, base.join("alias")).unwrap();
        assert!(!first.independent(&one(&base.join("alias"), true)));
        symlink(&a, b.join("route")).unwrap();
        assert!(!one(&b, true).independent(&one(&b.join("route/read.txt"), false)));
        assert!(!one(&a, true).independent(&one(&b.join("route/read.txt"), false)));
        assert!(!one(&b.join("route"), false).independent(&one(&a, false)));
        assert!(one(&a, true).independent(&one(&b, true)));
        assert!(first.local(Path::new("relative"), true).is_none());
        assert!(first.local(&a.join("../b"), true).is_none());
    }

    #[test]
    fn parallel_servers_are_reserved_even_for_alternative_credentials() {
        let mut left = Resources::default();
        let mut right = Resources::default();
        left.server("Build.Example.").unwrap();
        right.server("ci.example").unwrap();
        assert!(left.independent(&right));
        right.server("build.example").unwrap();
        assert!(!left.independent(&right));
        let mut ipv4 = Resources::default();
        let mut mapped = Resources::default();
        ipv4.server("127.0.0.1").unwrap();
        mapped.server("[::ffff:127.0.0.1]").unwrap();
        assert!(!ipv4.independent(&mapped));
        assert!(ipv4.server("").is_none());
    }

    #[test]
    fn parallel_admission_work_is_bounded() {
        let mut resources = Resources::default();
        for _ in 0..MAX_ROOTS {
            resources.local(Path::new("/"), false).unwrap();
        }
        assert!(resources.local(Path::new("/"), true).is_none());
    }
}
