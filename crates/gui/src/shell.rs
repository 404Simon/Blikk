use rune::{Cx, El, Transition, Tx, el, row, text};

use crate::preferences::Theme;
use crate::state::{Route, State};
use crate::theme::{self, Palette};
use crate::{
    albums, connect_page, dialogs, drives, import_page, photos, scrubber, settings, sidebar,
    viewer, welcome,
};

pub(crate) const MARGIN: f32 = 16.0;

pub(crate) struct Scene<'a> {
    pub(crate) state: &'a State,
    pub(crate) palette: Palette,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

pub(crate) fn photos_width(s: &State) -> f32 {
    (s.window.0 - sidebar::width(s) - MARGIN - scrubber::WIDTH).max(160.0)
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = match s.preferences.theme {
        Theme::System => cx.system_dark(),
        Theme::Light => false,
        Theme::Dark => true,
    };
    let p = Palette::new(dark);
    cx.focus_ring(2.0, 2.0, p.accent);
    let (width, height) = cx.window_size();
    let root = el().size(width, height).fill(p.page).on_layout_tx(
        |s: &mut State, [_, _, width, height], tx: &mut Tx| s.resize(width, height, tx),
    );
    if !s.is_loaded {
        return root.children(toast(s, &p));
    }
    if s.libraries.is_empty() {
        return root
            .child(welcome::view(s, &p, width, height))
            .children(drives::prompt(s, &p))
            .children(toast(s, &p));
    }
    let side = sidebar::width(s);
    let scene = Scene {
        state: s,
        palette: p,
        width: width - side,
        height,
    };
    let page = match s.route {
        Route::Photos | Route::Library(_) | Route::Album(_) => photos::view(&scene),
        Route::Albums => albums::view(&scene),
        Route::Connect => connect_page::view(&scene),
        Route::Import => import_page::view(&scene),
        Route::Settings => settings::view(&scene),
    };
    let content = el()
        .key("main")
        .absolute(side, 0.0)
        .size(width - side, height)
        .child(page);
    let behind = el()
        .size(width, height)
        .child(content)
        .child(sidebar::view(&scene));
    root.child(if s.viewer.is_some() {
        behind.inert().a11y_hidden()
    } else {
        behind
    })
    .children(s.viewer.is_none().then(|| drives::prompt(s, &p)).flatten())
    .children(
        s.viewer
            .as_ref()
            .map(|open| viewer::view(s, open, width, height)),
    )
    .children(
        s.dialog
            .as_ref()
            .map(|dialog| dialogs::view(s, &p, dialog, height)),
    )
    .children(toast(s, &p))
}

fn toast(s: &State, p: &Palette) -> Option<El> {
    let toast = s.toast.as_ref()?;
    Some(
        row()
            .key("toast")
            .pin(Some(0.0), None, Some(0.0), Some(MARGIN))
            .justify_center()
            .inert()
            .transition(Transition::offset(0.0, 12.0).combined(Transition::opacity()))
            .child(
                row()
                    .role("status")
                    .min_h(36.0)
                    .max_w_frac(0.8)
                    .px(16.0)
                    .py(8.0)
                    .items_center()
                    .radius(18.0)
                    .fill(p.ink)
                    .child(
                        text(toast.text.as_str())
                            .font(theme::BODY_STRONG)
                            .color(p.page)
                            .wrap()
                            .shrink(),
                    ),
            ),
    )
}
