use super::{HostCtx, Val, method, read_doc, with_app};
use crate::{App, files};

pub(super) fn bind_binary(ctx: &mut HostCtx<'_>, obj: Val, sid: &str, path: &str) {
    let (session, file) = (sid.to_owned(), path.to_owned());
    method(ctx, obj, "Binary", move |_, _| {
        let binary = read_doc(&session, &file, "CodeDocument.Binary", |app, sid, path| {
            files::split::ready_module(app).is_some_and(|m| (m.files_doc_binary)(app, sid, path))
        })?;
        Ok(Val::bool(binary))
    });
}

pub(super) fn bind(ctx: &mut HostCtx<'_>, obj: Val, sid: &str, path: &str) {
    let (session, file) = (sid.to_owned(), path.to_owned());
    method(ctx, obj, "WrapLines", move |_, _| {
        let wrap = read_doc(&session, &file, "CodeDocument.WrapLines", |app, _, path| {
            files::split::ready_module(app).is_none_or(|m| (m.file_wrap)(app, path))
        })?;
        Ok(Val::bool(wrap))
    });
    let (session, file) = (sid.to_owned(), path.to_owned());
    method(ctx, obj, "ToggleWrap", move |_, _| {
        let (sid, path) = (session.clone(), file.clone());
        with_app("CodeDocument.ToggleWrap", |app| {
            app.later(Box::new(move |s, tx| {
                if s.active_session_id() == Some(sid.as_str())
                    && let Some(m) = files::split::ready_module(s)
                {
                    s.set_file_wrap(&sid, &path, !(m.file_wrap)(s, &path));
                    tx.instant();
                }
            }));
            Ok(())
        })?;
        Ok(Val::UNDEFINED)
    });
    let (session, file) = (sid.to_owned(), path.to_owned());
    method(ctx, obj, "CanPreview", move |_, _| {
        let mode = read_doc(
            &session,
            &file,
            "CodeDocument.CanPreview",
            |app, sid, path| {
                files::split::ready_module(app).and_then(|m| (m.files_preview_mode)(app, sid, path))
            },
        )?;
        Ok(Val::bool(mode.is_some()))
    });
    let (session, file) = (sid.to_owned(), path.to_owned());
    method(ctx, obj, "ShowPreview", move |_, _| {
        let (sid, path) = (session.clone(), file.clone());
        with_app("CodeDocument.ShowPreview", |app| {
            app.later(Box::new(move |s, tx| {
                if s.active_session_id() == Some(sid.as_str())
                    && let Some(m) = files::split::ready_module(s)
                    && (m.files_preview_mode)(s, &sid, &path) == Some(false)
                {
                    (m.show_file_preview)(s, &sid, &path, tx);
                }
            }));
            Ok(())
        })?;
        Ok(Val::UNDEFINED)
    });
}
