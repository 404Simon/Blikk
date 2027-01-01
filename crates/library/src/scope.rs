use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scopes(BTreeSet<PathBuf>);

impl Scopes {
    pub fn everything() -> Self {
        Self(BTreeSet::from([PathBuf::new()]))
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().map(PathBuf::as_path)
    }

    pub fn add(&mut self, scope: PathBuf) {
        if scope.ancestors().any(|folder| self.0.contains(folder)) {
            return;
        }
        self.0.retain(|known| !known.starts_with(&scope));
        self.0.insert(scope);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_replaces_its_contents_and_absorbs_later_ones() {
        let mut scopes = Scopes::default();
        for scope in ["a/b", "a/c.jpg", "ab", "a", "a/d"] {
            scopes.add(scope.into());
        }

        let scopes: Vec<_> = scopes.iter().collect();
        assert_eq!(scopes, [Path::new("a"), Path::new("ab")]);
    }

    #[test]
    fn everything_absorbs_every_scope() {
        let mut scopes = Scopes::everything();
        scopes.add("a/b".into());

        assert_eq!(scopes, Scopes::everything());
    }
}
