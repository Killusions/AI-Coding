//! Tool-call image gallery aware of the timeline media experiment (`opencode#68464`):
//! hides images already claimed by a reply (`dedupe == Reply`) and renders 88 pt `Fill` tiles
//! while keeping Rune's default bento grid untouched whenever `transcript_media` is off.

use std::sync::Arc;

use opencode_kit::model::Attachment;
use opencode_ui::virtual_key::with_prefixed_key;
use rune::{El, SurfaceFit, Tx, col, el, icon, row, text};

use crate::TimelineHost;
use crate::activity::event_row::disclosure_trigger;
use crate::images::{
    OUTLINE_PHOTO, Strip as LightboxStrip, TileState, bento, classify_tile, failed_tile_icon,
    failed_tile_label, gallery, opens, shows, tile_ring, unavailable_chip,
};
use crate::media::turn::shown_tool_images;
use crate::palette::Pal;
use crate::style::UI;

const TILE_H: f32 = 88.0;

mod ops {
    use opencode_kit::model::Attachment;
    use rune::{El, Image};

    use super::{LightboxStrip, opens};
    use crate::TimelineHost;
    use crate::images::MediaStore;

    pub(super) trait ToolGalleryOps: 'static {
        fn media_store(&self) -> &MediaStore;
        fn width(&self) -> f32;
        fn open(&self, thumb: El, held: El, strip: LightboxStrip, img: Image) -> El;
        fn retry(&self, tile: El, retry: Attachment) -> El;
    }

    const _: Option<&dyn ToolGalleryOps> = None;

    impl<S: TimelineHost> ToolGalleryOps for S {
        fn media_store(&self) -> &MediaStore { <S as TimelineHost>::media_store(self) }
        fn width(&self) -> f32 { crate::genui::width(self) }
        fn open(&self, thumb: El, held: El, strip: LightboxStrip, img: Image) -> El { opens(self, thumb, held, strip, img, None) }
        fn retry(&self, tile: El, retry: Attachment) -> El {
            tile.on_press(move |s: &mut S, tx: &mut rune::Tx| {
                tx.instant();
                s.media_store().retry(&retry);
            })
        }
    }
}

#[inline]
pub(crate) fn gallery_for_tool<S: TimelineHost>(
    s: &S,
    p: &Pal,
    key: &str,
    files: &[Attachment],
    named: &[String],
) -> Option<El> {
    let count = files.iter().filter(|f| f.is_image()).count();
    if count == 0 {
        return gallery(s, p, key, files, false, 0.0, None);
    }
    let fold = format!("tool-image-fold:{key}");
    let open = crate::disclosure::is_open(s, &fold, false);
    let label = opencode_i18n::plural!("session.activity.images", count);
    let trigger = row().key("toggle").h(28.0).gap(5.0).center_y().shrink().min_w(0.0)
        .child(icon(&OUTLINE_PHOTO, 14.0).color(p.icon_muted).a11y_hidden())
        .child(text(label.clone()).font(UI).color(p.text).shrink().min_w(0.0).truncate_fade());
    let toggle = disclosure_trigger(p, trigger, label, open).focusable(true)
        .on_press(move |s: &mut S, tx: &mut Tx| {
            crate::disclosure::toggle_expanded(s, &fold);
            tx.instant();
        });
    let images = open.then(|| {
        if s.transcript_media() {
            gallery_for_tool_inner(s, p, key, files, named)
        } else {
            gallery(s, p, key, files, false, 0.0, None)
        }
    }).flatten();
    Some(col().key(format!("{key}-disclosure")).w_full().gap(4.0)
        .child(row().w_full().min_w(0.0).child(toggle)).children(images))
}

#[inline(never)]
fn gallery_for_tool_inner(
    s: &dyn ops::ToolGalleryOps,
    p: &Pal,
    key: &str,
    files: &[Attachment],
    named: &[String],
) -> Option<El> {
    let images: Vec<&Attachment> = shown_tool_images(files, named)
        .into_iter()
        .filter(|&f| shows(std::slice::from_ref(f)))
        .collect();
    if images.is_empty() {
        return None;
    }
    let strip: Arc<[Attachment]> = images.iter().map(|&f| f.clone()).collect();
    let store = s.media_store();
    let mut items = row().key(key.to_owned()).w_full().gap(8.0).flex_wrap().items_end();
    let mut has_tiles = false;
    let mut chips = Vec::new();
    for (i, f) in images.into_iter().enumerate() {
        let k = format!("img-{i}");
        #[cfg(target_arch = "wasm32")]
        let (nat_w, nat_h) = store.thumbnail_size(f);
        // At 88 pt high and at most 2.5:1, every tile fits the 240 pt decode target.
        // On native, measure after adopting fetched bytes or a prefetched inline copy.
        let state = classify_tile(store, f, 240.0);
        #[cfg(not(target_arch = "wasm32"))]
        let (nat_w, nat_h) = store.thumbnail_size(f);
        let aspect = (nat_w / nat_h.max(1.0)).clamp(0.5, 2.5);
        let max_w = s.width().max(TILE_H);
        let w = (TILE_H * aspect).clamp(TILE_H * 0.6, max_w).round();
        let h = TILE_H;
        let ring = tile_ring("border", p.border);
        let base = el().key(k.clone()).label(f.name.clone()).size(w, h).radius(bento::RADIUS).fill(p.layer2);
        match state {
            TileState::Ready(img) => {
                has_tiles = true;
                let thumb = base.pixels_fit(img.pixels(), SurfaceFit::Fill).child(ring);
                let held = with_prefixed_key(&k, "-held", |hk| el().key(hk)).size(w, h);
                items = items.child(s.open(thumb, held, LightboxStrip::new(key, strip.clone(), i), img));
            }
            TileState::Loading => {
                has_tiles = true;
                items = items.child(base.child(ring));
            }
            TileState::Failed => {
                has_tiles = true;
                let err_label = failed_tile_label();
                let failed = base.center().child(failed_tile_icon(p)).child(ring);
                if f.media.is_some() {
                    items = items.child(s.retry(failed.role("button").label(err_label).cursor(rune::Cursor::Pointer), f.clone()));
                } else {
                    items = items.child(failed.role("img").label(err_label));
                }
            }
            TileState::Unavailable => chips.push(unavailable_chip(p, k, f)),
        }
    }
    let mut out = col().w_full().pb(8.0).gap(8.0);
    if has_tiles {
        out = out.child(items);
    }
    if !chips.is_empty() {
        out = out.child(with_prefixed_key(key, "-chips", |k| row().key(k)).w_full().gap(8.0).flex_wrap().children(chips));
    }
    Some(out)
}
