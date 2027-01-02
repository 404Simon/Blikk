use std::sync::LazyLock;

use icondata_core::Icon as IconData;
use rune::text::icon::OwnedIcon;
use rune::{El, icon};

macro_rules! icons {
    ($($name:ident => $data:ident),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Icon { $($name),* }

        impl Icon {
            pub(crate) fn draw(self, size: f32) -> El {
                match self {
                    $(Self::$name => {
                        static ICON: LazyLock<OwnedIcon> =
                            LazyLock::new(|| outline(stringify!($name), icondata_lu::$data));
                        icon(ICON.clone(), size)
                    })*
                }
            }
        }
    };
}

icons! {
    Album => LuLibrary,
    AlbumAdd => LuFolderPlus,
    Back => LuArrowLeft,
    Busy => LuLoaderCircle,
    Check => LuCheck,
    ChevronDown => LuChevronDown,
    ChevronLeft => LuChevronLeft,
    ChevronRight => LuChevronRight,
    Clock => LuClock,
    Close => LuX,
    Drive => LuUsb,
    Edit => LuPencil,
    Eye => LuEye,
    Folder => LuFolder,
    FullScreen => LuMaximize,
    Import => LuImport,
    Info => LuInfo,
    Live => LuCircleDot,
    Minus => LuMinus,
    Mute => LuVolumeX,
    Pause => LuPause,
    Phone => LuSmartphone,
    Photos => LuImages,
    Play => LuPlay,
    Plus => LuPlus,
    Settings => LuSettings,
    Sidebar => LuPanelLeft,
    Trash => LuTrash2,
    Unreadable => LuImageOff,
    Volume => LuVolume2,
    Warning => LuTriangleAlert,
    ZoomIn => LuZoomIn,
    ZoomOut => LuZoomOut,
}

fn outline(name: &'static str, data: IconData) -> OwnedIcon {
    let drawing = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
        data.data
    );
    OwnedIcon::svg(name, drawing)
}
