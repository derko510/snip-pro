//! Markup editor window: port of ../EditorForm.cs.

mod icons;
pub mod model;
mod view;

use crate::image::Image;
use std::path::PathBuf;
use view::create_window;
use windows::Win32::Foundation::HWND;

/// Open the markup editor on a copy of `img`. `path`: the saved file, if any (Ctrl+S / auto-save writes back).
pub fn open(img: Image, path: Option<PathBuf>) -> HWND {
    create_window(img, path, true)
}

/// Create the markup editor window, optionally hidden (for headless tests).
#[allow(dead_code)]
pub(crate) fn create(img: Image, path: Option<PathBuf>, visible: bool) -> HWND {
    create_window(img, path, visible)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::{self, Color, Rect};
    use crate::theme;
    use crate::win;
    use model::{EditorDoc, Mark, MarkKind, Tool, SWATCHES};
    use view::EditorState;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT,
        VK_UP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, WM_CHAR, WM_KEYDOWN,
        WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    };

    fn open_headless(img: Image) -> HWND {
        let hwnd = create(img, None, false);
        assert!(win::is_window(hwnd));
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                1200,
                900,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        win::pump();
        hwnd
    }

    fn at(hwnd: HWND, x: i32, y: i32) -> (i32, i32) {
        win::with::<EditorState, _>(hwnd, |s| {
            let (sx, sy) = s.to_screen_f((x as f32, y as f32));
            (sx.round() as i32, sy.round() as i32)
        })
        .unwrap()
    }

    fn move_to(hwnd: HWND, p: (i32, i32)) {
        win::send(hwnd, WM_MOUSEMOVE, 0, win::make_lparam(p.0, p.1));
    }

    fn click(hwnd: HWND, p: (i32, i32)) {
        move_to(hwnd, p);
        win::send(hwnd, WM_LBUTTONDOWN, 1, win::make_lparam(p.0, p.1));
        win::send(hwnd, WM_LBUTTONUP, 0, win::make_lparam(p.0, p.1));
    }

    fn dblclick(hwnd: HWND, p: (i32, i32)) {
        move_to(hwnd, p);
        win::send(hwnd, WM_LBUTTONDBLCLK, 1, win::make_lparam(p.0, p.1));
        win::send(hwnd, WM_LBUTTONUP, 0, win::make_lparam(p.0, p.1));
    }

    fn drag(hwnd: HWND, a: (i32, i32), b: (i32, i32)) {
        move_to(hwnd, a);
        win::send(hwnd, WM_LBUTTONDOWN, 1, win::make_lparam(a.0, a.1));
        let steps = 5;
        for i in 1..=steps {
            let x = a.0 + (b.0 - a.0) * i / steps;
            let y = a.1 + (b.1 - a.1) * i / steps;
            win::send(hwnd, WM_MOUSEMOVE, 1, win::make_lparam(x, y));
        }
        win::send(hwnd, WM_LBUTTONUP, 0, win::make_lparam(b.0, b.1));
    }

    fn key_down(hwnd: HWND, vk: u16) {
        win::send(hwnd, WM_KEYDOWN, vk as usize, 0);
    }

    fn send_char(hwnd: HWND, ch: char) {
        win::send(hwnd, WM_CHAR, ch as usize, 0);
    }

    fn send_text(hwnd: HWND, s: &str) {
        for ch in s.chars() {
            send_char(hwnd, ch);
        }
    }

    fn btn_pos(hwnd: HWND, id: &str) -> (i32, i32) {
        win::with::<EditorState, _>(hwnd, |s| s.btn_center(id))
            .flatten()
            .unwrap_or_else(|| panic!("missing button {id}"))
    }

    fn picture(w: u32, h: u32) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.set(x, y, [(x * 3) as u8, (y * 5) as u8, ((x + y) * 2) as u8, 255]);
            }
        }
        img
    }

    // ---------------------------------------------------------------- model tests (no window)

    #[test]
    fn model_undo_redo_and_hit_testing() {
        let img = Image::filled(200, 150, [255, 255, 255, 255]);
        let mut doc = EditorDoc::new(img);
        let id = doc.commit(Mark::new(
            SWATCHES[0],
            6.0,
            MarkKind::Arrow {
                a: (20.0, 75.0),
                b: (180.0, 75.0),
            },
        ));
        assert_eq!(doc.marks.len(), 1);
        assert!(doc.top_hit((100.0, 75.0), 6.0, false).is_some());
        assert!(doc.top_hit((100.0, 20.0), 6.0, false).is_none());

        let out = doc.render();
        assert_ne!(out.get(100, 75), [255, 255, 255, 255]);

        assert!(doc.undo().is_some());
        assert!(doc.marks.is_empty());
        assert!(doc.redo().is_some());
        assert_eq!(doc.marks[0].id, id);
    }

    // ---------------------------------------------------------------- headless window tests

    #[test]
    fn drawing_a_rectangle_burns_into_the_saved_image_and_undo_removes_it() {
        win::test_thread(|| {
            let img = Image::filled(400, 300, [255, 255, 255, 255]);
            let hwnd = open_headless(img);

            click(hwnd, btn_pos(hwnd, "box"));
            drag(hwnd, at(hwnd, 50, 50), at(hwnd, 250, 200));

            let count = win::with::<EditorState, _>(hwnd, |s| s.doc.marks.len()).unwrap();
            assert_eq!(count, 1);

            let out1 = win::with::<EditorState, _>(hwnd, |s| s.doc.render()).unwrap();
            assert_ne!(out1.get(50, 125), [255, 255, 255, 255]); // left edge of box

            click(hwnd, btn_pos(hwnd, "undo"));
            let count_after = win::with::<EditorState, _>(hwnd, |s| s.doc.marks.len()).unwrap();
            assert_eq!(count_after, 0);

            let out2 = win::with::<EditorState, _>(hwnd, |s| s.doc.render()).unwrap();
            assert_eq!(out2.get(50, 125), [255, 255, 255, 255]);

            win::destroy(hwnd);
        });
    }

    #[test]
    fn select_tool_moves_a_mark_as_one_undo_step() {
        win::test_thread(|| {
            let img = Image::filled(400, 300, [255, 255, 255, 255]);
            let hwnd = open_headless(img);

            click(hwnd, btn_pos(hwnd, "box"));
            drag(hwnd, at(hwnd, 50, 50), at(hwnd, 150, 150));
            let before = win::with::<EditorState, _>(hwnd, |s| s.doc.marks[0].bounds()).unwrap();

            click(hwnd, btn_pos(hwnd, "select"));
            drag(hwnd, at(hwnd, 50, 100), at(hwnd, 110, 140));
            let after = win::with::<EditorState, _>(hwnd, |s| s.doc.marks[0].bounds()).unwrap();
            assert!(
                after.x - before.x > 40.0 && after.y - before.y > 25.0,
                "moved from {before:?} to {after:?}"
            );

            click(hwnd, btn_pos(hwnd, "undo"));
            let restored = win::with::<EditorState, _>(hwnd, |s| s.doc.marks[0].bounds()).unwrap();
            assert_eq!(restored, before);

            win::destroy(hwnd);
        });
    }

    #[test]
    fn crop_keeps_only_the_dragged_area() {
        win::test_thread(|| {
            let img = picture(400, 300);
            let hwnd = open_headless(img);

            click(hwnd, btn_pos(hwnd, "crop"));
            drag(hwnd, at(hwnd, 100, 50), at(hwnd, 300, 250));

            let output = win::with::<EditorState, _>(hwnd, |s| s.doc.render()).unwrap();
            assert!((195..=205).contains(&output.w), "width={}", output.w);
            assert!((195..=205).contains(&output.h), "height={}", output.h);

            win::destroy(hwnd);
        });
    }

    #[test]
    fn eraser_removes_a_mark() {
        win::test_thread(|| {
            let img = Image::filled(400, 300, [255, 255, 255, 255]);
            let hwnd = open_headless(img);

            click(hwnd, btn_pos(hwnd, "arrow"));
            drag(hwnd, at(hwnd, 50, 150), at(hwnd, 350, 150));
            assert_eq!(
                win::with::<EditorState, _>(hwnd, |s| s.doc.marks.len()).unwrap(),
                1
            );

            click(hwnd, btn_pos(hwnd, "eraser"));
            click(hwnd, at(hwnd, 200, 150));
            assert_eq!(
                win::with::<EditorState, _>(hwnd, |s| s.doc.marks.len()).unwrap(),
                0
            );

            win::destroy(hwnd);
        });
    }

    #[test]
    fn typing_text_with_the_text_tool_produces_a_text_mark() {
        win::test_thread(|| {
            let img = Image::filled(500, 350, [255, 255, 255, 255]);
            let hwnd = open_headless(img);

            // Switch to Text tool via keyboard shortcut 'T'
            key_down(hwnd, b'T' as u16);
            assert_eq!(
                win::with::<EditorState, _>(hwnd, |s| s.tool).unwrap(),
                Tool::Text
            );

            // Click on canvas to start text entry
            click(hwnd, at(hwnd, 40, 60));
            assert!(win::with::<EditorState, _>(hwnd, |s| s.text_edit.is_some()).unwrap());

            // Type "Helo", move left, insert 'l', Enter for newline, "World!", backspace, '!', Home/End/Delete test
            send_text(hwnd, "Helo");
            key_down(hwnd, VK_LEFT.0);
            send_char(hwnd, 'l');
            key_down(hwnd, VK_END.0);
            key_down(hwnd, VK_RETURN.0);
            send_text(hwnd, "Woorld");
            key_down(hwnd, VK_HOME.0);
            key_down(hwnd, VK_RIGHT.0);
            key_down(hwnd, VK_RIGHT.0);
            key_down(hwnd, VK_DELETE.0); // removes extra 'o' -> "World"
            key_down(hwnd, VK_END.0);
            send_char(hwnd, '?');
            key_down(hwnd, VK_BACK.0); // removes '?'
            send_char(hwnd, '!');

            // Finish with Escape
            key_down(hwnd, VK_ESCAPE.0);

            let (count, text) = win::with::<EditorState, _>(hwnd, |s| {
                let txt = match s.doc.marks.first().map(|m| &m.kind) {
                    Some(MarkKind::Text { text, .. }) => text.clone(),
                    _ => String::new(),
                };
                (s.doc.marks.len(), txt)
            })
            .unwrap();
            assert_eq!(count, 1);
            assert_eq!(text, "Hello\nWorld!");

            // Verify pixels burned into rendered image
            let out = win::with::<EditorState, _>(hwnd, |s| s.doc.render()).unwrap();
            let non_white = (30..250)
                .flat_map(|x| (50..160).map(move |y| (x, y)))
                .filter(|&(x, y)| out.get(x, y) != [255, 255, 255, 255])
                .count();
            assert!(non_white > 50, "expected rendered text pixels, got {non_white}");

            // Double-click in Select tool re-opens existing text, click outside commits
            key_down(hwnd, b'V' as u16);
            let center = win::with::<EditorState, _>(hwnd, |s| {
                let b = s.doc.marks[0].bounds();
                let sc = s.to_screen_f((b.x + b.w / 2.0, b.y + b.h / 2.0));
                (sc.0.round() as i32, sc.1.round() as i32)
            })
            .unwrap();
            dblclick(hwnd, center);
            assert!(win::with::<EditorState, _>(hwnd, |s| s.text_edit.is_some()).unwrap());
            key_down(hwnd, VK_UP.0);
            key_down(hwnd, VK_DOWN.0);
            send_char(hwnd, '!');
            // Click outside (on toolbar) or canvas outside to finish
            click(hwnd, at(hwnd, 450, 300));
            let edited_text = win::with::<EditorState, _>(hwnd, |s| {
                match &s.doc.marks[0].kind {
                    MarkKind::Text { text, .. } => text.clone(),
                    _ => String::new(),
                }
            })
            .unwrap();
            assert_eq!(edited_text, "Hello\nWorld!!");

            win::destroy(hwnd);
        });
    }

    #[test]
    fn zoom_keeps_the_image_under_the_cursor() {
        win::test_thread(|| {
            let img = picture(800, 600);
            let hwnd = open_headless(img);

            // Pick a cursor point inside the view (offset from center so panning/clamping isn't trivial)
            let anchor = win::with::<EditorState, _>(hwnd, |s| {
                (s.view.x + s.view.w / 3, s.view.y + s.view.h / 3)
            })
            .unwrap();

            // Zoom to 200% (so image is larger than canvas and anchor stays pinned)
            win::with::<EditorState, _>(hwnd, |s| {
                s.zoom_at(hwnd, 2.0, anchor);
            });
            let img_at_2x = win::with::<EditorState, _>(hwnd, |s| s.to_image(anchor)).unwrap();

            // Zoom to 400% around the same anchor
            win::with::<EditorState, _>(hwnd, |s| {
                s.zoom_at(hwnd, 4.0, anchor);
            });
            let img_at_4x = win::with::<EditorState, _>(hwnd, |s| s.to_image(anchor)).unwrap();

            assert!(
                (img_at_2x.0 - img_at_4x.0).abs() <= 1.0
                    && (img_at_2x.1 - img_at_4x.1).abs() <= 1.0,
                "image point drifted: 2x={img_at_2x:?} 4x={img_at_4x:?}"
            );

            win::destroy(hwnd);
        });
    }

    #[test]
    fn recolor_and_resize_selected_mark() {
        win::test_thread(|| {
            let img = Image::filled(400, 300, [255, 255, 255, 255]);
            let hwnd = open_headless(img);

            click(hwnd, btn_pos(hwnd, "box"));
            drag(hwnd, at(hwnd, 50, 50), at(hwnd, 200, 150));

            click(hwnd, btn_pos(hwnd, "select"));
            click(hwnd, at(hwnd, 50, 100));
            assert!(win::with::<EditorState, _>(hwnd, |s| s.sel.is_some()).unwrap());

            click(hwnd, btn_pos(hwnd, "color0")); // Blue
            click(hwnd, btn_pos(hwnd, "size2")); // Thick

            let (col, width) = win::with::<EditorState, _>(hwnd, |s| {
                let m = &s.doc.marks[0];
                (m.color, m.width)
            })
            .unwrap();
            assert_eq!(col, SWATCHES[0]);
            assert_eq!(width, model::PEN_WIDTHS[2]);

            win::destroy(hwnd);
        });
    }

    /// Writes editor.png when SNIPPRO_SHOTS names a folder.
    #[test]
    fn screenshot_for_review() {
        let Ok(dir) = std::env::var("SNIPPRO_SHOTS") else {
            return;
        };
        if dir.is_empty() {
            return;
        }
        std::fs::create_dir_all(&dir).unwrap();

        win::test_thread(move || {
            // White ruled paper picture similar to the C# reference
            let mut img = Image::filled(901, 499, [255, 255, 255, 255]);
            for y in (40..499).step_by(62) {
                for x in 0..901 {
                    img.set(x, y, [238, 238, 240, 255]);
                }
            }
            let hwnd = create(img, Some(PathBuf::from("Snip 2026-12-13 043033.png")), false);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    980,
                    680,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            win::pump();

            // Blue rectangle
            click(hwnd, btn_pos(hwnd, "color0"));
            click(hwnd, btn_pos(hwnd, "box"));
            drag(hwnd, at(hwnd, 200, 100), at(hwnd, 385, 175));

            // Red arrow
            click(hwnd, btn_pos(hwnd, "color1"));
            click(hwnd, btn_pos(hwnd, "arrow"));
            drag(hwnd, at(hwnd, 600, 355), at(hwnd, 495, 275));

            // Text mark
            click(hwnd, btn_pos(hwnd, "color5")); // Black
            click(hwnd, btn_pos(hwnd, "text"));
            click(hwnd, at(hwnd, 220, 235));
            send_text(hwnd, "Snip Pro");
            key_down(hwnd, VK_ESCAPE.0);

            // Switch back to Box tool with Blue selected like the C# reference shot
            click(hwnd, btn_pos(hwnd, "color0"));
            click(hwnd, btn_pos(hwnd, "box"));
            move_to(hwnd, at(hwnd, 10, 10));

            let (cw, ch) = win::client_size(hwnd);
            let shot = win::with::<EditorState, _>(hwnd, |s| {
                gfx::render_offscreen(cw, ch, |c| s.render_to_canvas(c, None))
            })
            .unwrap();
            let out_path = PathBuf::from(&dir).join("editor.png");
            shot.save_png(&out_path).unwrap();
            assert!(out_path.exists());

            // Also capture a state with active text editing (blue caret + dashed outline)
            click(hwnd, btn_pos(hwnd, "color0"));
            click(hwnd, btn_pos(hwnd, "text"));
            click(hwnd, at(hwnd, 220, 310));
            send_text(hwnd, "Editing");
            let shot_text = win::with::<EditorState, _>(hwnd, |s| {
                gfx::render_offscreen(cw, ch, |c| s.render_to_canvas(c, None))
            })
            .unwrap();
            shot_text
                .save_png(&PathBuf::from(&dir).join("editor-text.png"))
                .unwrap();

            let _ = Rect::default();
            let _ = theme::EDITOR_BG;
            let _ = Color::rgb(0, 0, 0);
            win::destroy(hwnd);
        });
    }
}
