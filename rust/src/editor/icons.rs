//! Toolbar icons matching ../EditorForm.cs `Icons.Draw`.

use crate::gfx::{Canvas, Cap, Color, Rect, RectF};
use windows::Win32::Graphics::GdiPlus::*;

pub fn draw_icon(c: &mut Canvas, id: &str, box_r: Rect, ink: Color, u: f32, swatch: Option<Color>) {
    let cx = box_r.x as f32 + box_r.w as f32 / 2.0;
    let cy = box_r.y as f32 + box_r.h as f32 / 2.0;
    let w = 1.6 * u;

    match id {
        "select" => {
            let ox = cx - 4.6 * u;
            let oy = cy - 8.2 * u;
            let p = |x: f32, y: f32| (ox + x * u, oy + y * u);
            draw_polygon(
                c,
                &[
                    p(0.0, 0.0),
                    p(0.0, 14.0),
                    p(3.5, 10.7),
                    p(6.1, 16.3),
                    p(8.4, 15.3),
                    p(5.8, 9.7),
                    p(10.4, 9.7),
                ],
                ink,
                w,
            );
        }
        "pen" => {
            let pts = [
                (cx + 6.0 * u, cy - 8.0 * u),
                (cx + 9.0 * u, cy - 5.0 * u),
                (cx - 4.0 * u, cy + 8.0 * u),
                (cx - 8.0 * u, cy + 9.0 * u),
                (cx - 7.0 * u, cy + 5.0 * u),
            ];
            draw_polygon(c, &pts, ink, w);
            if let Some(sc) = swatch {
                c.fill_polygon(
                    &[
                        (cx - 5.5 * u, cy + 6.5 * u),
                        (cx - 8.0 * u, cy + 9.0 * u),
                        (cx - 7.3 * u, cy + 5.6 * u),
                    ],
                    sc,
                );
            }
        }
        "hl" => {
            let pts = [
                (cx + 3.0 * u, cy - 9.0 * u),
                (cx + 8.0 * u, cy - 4.0 * u),
                (cx - 1.0 * u, cy + 5.0 * u),
                (cx - 6.0 * u, cy),
            ];
            draw_polygon(c, &pts, ink, w);
            c.line(cx - 6.0 * u, cy, cx - 8.0 * u, cy + 4.0 * u, ink, w, Cap::Round);
            c.line(cx - 8.0 * u, cy + 4.0 * u, cx - 1.0 * u, cy + 5.0 * u, ink, w, Cap::Round);
            if let Some(sc) = swatch {
                c.fill_rect(
                    RectF::new(cx - 9.0 * u, cy + 7.5 * u, 18.0 * u, 2.5 * u),
                    sc.with_alpha(200),
                );
            }
        }
        "arrow" => {
            c.line(cx - 7.0 * u, cy + 7.0 * u, cx + 6.0 * u, cy - 6.0 * u, ink, w, Cap::Round);
            c.polyline(
                &[
                    (cx - 1.0 * u, cy - 7.0 * u),
                    (cx + 7.0 * u, cy - 7.0 * u),
                    (cx + 7.0 * u, cy + 1.0 * u),
                ],
                ink,
                w,
                Cap::Round,
            );
        }
        "box" => {
            draw_round_rect_stroke(c, RectF::new(cx - 8.0 * u, cy - 6.0 * u, 16.0 * u, 12.0 * u), ink, w);
        }
        "text" => {
            c.line(cx - 7.0 * u, cy - 7.0 * u, cx + 7.0 * u, cy - 7.0 * u, ink, w, Cap::Round);
            c.line(cx, cy - 7.0 * u, cx, cy + 8.0 * u, ink, w, Cap::Round);
            c.line(cx - 3.0 * u, cy + 8.0 * u, cx + 3.0 * u, cy + 8.0 * u, ink, w, Cap::Round);
        }
        "eraser" => {
            let pts = [
                (cx - 9.0 * u, cy + 3.0 * u),
                (cx + 1.0 * u, cy - 7.0 * u),
                (cx + 8.0 * u, cy),
                (cx + 1.0 * u, cy + 7.0 * u),
                (cx - 5.0 * u, cy + 7.0 * u),
            ];
            draw_polygon(c, &pts, ink, w);
            c.line(cx - 4.0 * u, cy - 2.0 * u, cx + 4.0 * u, cy + 6.0 * u, ink, w, Cap::Round);
            c.line(cx + 1.0 * u, cy + 7.0 * u, cx + 9.0 * u, cy + 7.0 * u, ink, w, Cap::Round);
        }
        "crop" => {
            c.polyline(
                &[
                    (cx - 5.0 * u, cy - 9.0 * u),
                    (cx - 5.0 * u, cy + 5.0 * u),
                    (cx + 9.0 * u, cy + 5.0 * u),
                ],
                ink,
                w,
                Cap::Round,
            );
            c.polyline(
                &[
                    (cx - 9.0 * u, cy - 5.0 * u),
                    (cx + 5.0 * u, cy - 5.0 * u),
                    (cx + 5.0 * u, cy + 9.0 * u),
                ],
                ink,
                w,
                Cap::Round,
            );
        }
        "undo" | "redo" => {
            c.save();
            if id == "redo" {
                c.translate(cx * 2.0, 0.0);
                c.scale(-1.0, 1.0);
            }
            draw_arc(c, cx - 5.0 * u, cy - 5.0 * u, 13.0 * u, 11.0 * u, 180.0, 230.0, ink, w);
            c.polyline(
                &[
                    (cx - 8.0 * u, cy - 4.0 * u),
                    (cx - 5.0 * u, cy + 1.0 * u),
                    (cx - 0.5 * u, cy - 2.5 * u),
                ],
                ink,
                w,
                Cap::Round,
            );
            c.restore();
        }
        "copy" => {
            draw_round_rect_stroke(c, RectF::new(cx - 4.0 * u, cy - 4.0 * u, 11.0 * u, 12.0 * u), ink, w);
            c.polyline(
                &[
                    (cx - 7.0 * u, cy + 4.0 * u),
                    (cx - 7.0 * u, cy - 8.0 * u),
                    (cx + 3.0 * u, cy - 8.0 * u),
                ],
                ink,
                w,
                Cap::Round,
            );
        }
        "save" => {
            c.line(cx, cy - 8.0 * u, cx, cy + 3.0 * u, ink, w, Cap::Round);
            c.polyline(
                &[
                    (cx - 4.5 * u, cy - 1.5 * u),
                    (cx, cy + 3.0 * u),
                    (cx + 4.5 * u, cy - 1.5 * u),
                ],
                ink,
                w,
                Cap::Round,
            );
            c.polyline(
                &[
                    (cx - 8.0 * u, cy + 3.0 * u),
                    (cx - 8.0 * u, cy + 8.0 * u),
                    (cx + 8.0 * u, cy + 8.0 * u),
                    (cx + 8.0 * u, cy + 3.0 * u),
                ],
                ink,
                w,
                Cap::Round,
            );
        }
        _ => {}
    }
}

fn draw_polygon(c: &mut Canvas, pts: &[(f32, f32)], col: Color, width: f32) {
    let v: Vec<PointF> = pts.iter().map(|&(x, y)| PointF { X: x, Y: y }).collect();
    unsafe {
        let mut p: *mut GpPen = std::ptr::null_mut();
        GdipCreatePen1(col.argb(), width, UnitPixel, &mut p);
        GdipSetPenLineCap197819(p, LineCapRound, LineCapRound, DashCapFlat);
        GdipSetPenLineJoin(p, LineJoinRound);
        GdipDrawPolygon(c.graphics(), p, v.as_ptr(), v.len() as i32);
        GdipDeletePen(p);
    }
}

fn draw_round_rect_stroke(c: &mut Canvas, r: RectF, col: Color, width: f32) {
    unsafe {
        let mut p: *mut GpPen = std::ptr::null_mut();
        GdipCreatePen1(col.argb(), width, UnitPixel, &mut p);
        GdipSetPenLineCap197819(p, LineCapRound, LineCapRound, DashCapFlat);
        GdipSetPenLineJoin(p, LineJoinRound);
        GdipDrawRectangle(c.graphics(), p, r.x, r.y, r.w, r.h);
        GdipDeletePen(p);
    }
}

fn draw_arc(
    c: &mut Canvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    start_angle: f32,
    sweep_angle: f32,
    col: Color,
    width: f32,
) {
    unsafe {
        let mut p: *mut GpPen = std::ptr::null_mut();
        GdipCreatePen1(col.argb(), width, UnitPixel, &mut p);
        GdipSetPenLineCap197819(p, LineCapRound, LineCapRound, DashCapFlat);
        GdipSetPenLineJoin(p, LineJoinRound);
        GdipDrawArc(c.graphics(), p, x, y, w, h, start_angle, sweep_angle);
        GdipDeletePen(p);
    }
}
