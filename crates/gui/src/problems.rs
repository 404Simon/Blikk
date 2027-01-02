use blikk_core::problem::Problem;

use crate::numbers::bytes_label;
use crate::texts::say;

pub(crate) fn words(problem: &Problem) -> String {
    match problem {
        Problem::MissingSpace { bytes } => {
            return say!("problem.missing_space", size = bytes_label(*bytes));
        }
        Problem::ComputerFull { bytes } => {
            return say!("problem.computer_full", size = bytes_label(*bytes));
        }
        Problem::FolderInLibrary { library } => {
            return say!("problem.folder_in_library", library = library);
        }
        Problem::Importing { device } => return say!("problem.importing", device = device),
        Problem::Disconnected => say!("problem.disconnected"),
        Problem::InUse => say!("problem.in_use"),
        Problem::Forbidden => say!("problem.forbidden"),
        Problem::Untrusted => say!("problem.untrusted"),
        Problem::Unresponsive => say!("problem.unresponsive"),
        Problem::Unreadable => say!("problem.unreadable"),
        Problem::MissingCodec => say!("problem.missing_codec"),
        Problem::Changed => say!("problem.changed"),
        Problem::Damaged => say!("problem.damaged"),
        Problem::Raced => say!("problem.raced"),
        Problem::LibraryOnDevice => say!("problem.library_on_device"),
        Problem::Busy => say!("problem.busy"),
        Problem::Full => say!("problem.full"),
        Problem::Unwritable => say!("problem.unwritable"),
        Problem::FolderOutside => say!("problem.folder_outside"),
        Problem::FolderHidden => say!("problem.folder_hidden"),
        Problem::OwnFolder => say!("problem.folder_own"),
        Problem::NoName => say!("problem.no_name"),
        Problem::PhotoGone => say!("problem.gone"),
        Problem::PhotoOffline => say!("problem.photo_offline"),
        Problem::DriveClosed => say!("problem.drive_closed"),
        Problem::LibraryOffline => say!("problem.library_offline"),
        Problem::LibraryEmpty => say!("problem.library_empty"),
        Problem::NoImport => say!("problem.no_import"),
        Problem::NoService => say!("problem.no_service"),
        Problem::Unexpected => say!("problem.unexpected"),
    }
    .to_owned()
}
