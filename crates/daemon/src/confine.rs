use std::io;
use std::path::Path;

use blikk_core::paths::Paths;
use landlock::{
    ABI, AccessFs, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetError, RulesetStatus,
    path_beneath_rules,
};

const ABI: ABI = ABI::V3;

pub(crate) fn to_own_folders(paths: &Paths) -> io::Result<()> {
    let own = [
        paths.data.as_path(),
        &paths.cache,
        &paths.runtime,
        Path::new("/dev"),
    ];
    let status = restrict(&own).map_err(io::Error::other)?;
    if status == RulesetStatus::NotEnforced {
        tracing::warn!("this kernel cannot keep the service from writing to libraries");
    }
    Ok(())
}

fn restrict(writable: &[&Path]) -> Result<RulesetStatus, RulesetError> {
    let status = Ruleset::default()
        .handle_access(AccessFs::from_write(ABI))?
        .create()?
        .add_rules(path_beneath_rules(writable, AccessFs::from_write(ABI)))?
        .restrict_self()?;
    Ok(status.ruleset)
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "this test tries what is forbidden"
)]
mod tests {
    use std::fs;
    use std::io::ErrorKind;

    use super::*;

    #[test]
    fn the_service_can_only_write_to_its_own_folders() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::within(folder.path());
        for own in [&paths.data, &paths.cache, &paths.runtime] {
            fs::create_dir_all(own).unwrap();
        }
        let photo = folder.path().join("photo.jpg");
        fs::write(&photo, "photo").unwrap();

        std::thread::scope(|scope| {
            scope.spawn(|| {
                to_own_folders(&paths).unwrap();

                fs::write(paths.cache.join("thumbnail"), "fine").unwrap();
                assert_eq!(fs::read(&photo).unwrap(), b"photo");
                for denied in [
                    fs::write(&photo, "changed"),
                    fs::remove_file(&photo),
                    fs::rename(&photo, paths.cache.join("stolen")),
                    fs::write(folder.path().join("new.jpg"), "new"),
                ] {
                    assert_eq!(denied.unwrap_err().kind(), ErrorKind::PermissionDenied);
                }
            });
        });
        assert_eq!(fs::read(&photo).unwrap(), b"photo");
    }
}
