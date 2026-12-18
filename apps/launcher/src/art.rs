//! Original vector artwork. All geometry is in logical units, including at high DPI.
use eframe::egui::*;

pub const ROSE: Color32 = Color32::from_rgb(255, 118, 172);
pub const INK: Color32 = Color32::from_rgb(14, 13, 18);
pub fn icon() -> IconData {
    let mut rgba = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            let u = x + y / 3;
            let c = if (12..52).contains(&y)
                && ((24..34).contains(&u)
                    || (39..49).contains(&u)
                    || (54..64).contains(&u) && y > 28)
            {
                ROSE
            } else {
                INK
            };
            rgba.extend(c.to_array());
        }
    }
    IconData {
        rgba,
        width: 64,
        height: 64,
    }
}
fn color(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}
fn strip(p: &Painter, r: Rect, c: [Color32; 4]) {
    let mut m = Mesh::default();
    for (pos, tint) in [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
    ]
    .into_iter()
    .zip(c)
    {
        m.colored_vertex(pos, tint);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

pub fn mark(p: &Painter, pos: Pos2) {
    for (x, y) in [(0., 0.), (12., 0.), (24., 12.)] {
        let start = pos + vec2(x, 24.);
        let top = pos + vec2(x + 8. - y / 3., y);
        p.add(Shape::convex_polygon(
            vec![start, top, top + vec2(8., 0.), start + vec2(8., 0.)],
            ROSE,
            Stroke::NONE,
        ));
    }
}

// One stroke width for every navigation symbol.
pub fn glyph(p: &Painter, center: Pos2, page: usize, tint: Color32) {
    let pt = |x, y| center + vec2(x, y);
    let s = Stroke::new(1.5_f32, tint);
    let line = |v: &[(f32, f32)]| {
        p.add(Shape::line(v.iter().map(|&(x, y)| pt(x, y)).collect(), s));
    };
    let square = |x, y, w, h| {
        p.rect_stroke(
            Rect::from_min_size(pt(x, y), vec2(w, h)),
            2,
            s,
            StrokeKind::Middle,
        );
    };
    let ring = |x, y, r| {
        p.circle_stroke(pt(x, y), r, s);
    };
    match page {
        0 => line(&[
            (-7., -1.),
            (0., -7.),
            (7., -1.),
            (7., 7.),
            (2., 7.),
            (2., 2.),
            (-2., 2.),
            (-2., 7.),
            (-7., 7.),
            (-7., -1.),
        ]),
        1 => {
            square(-8., -6., 16., 11.);
            line(&[(0., 5.), (0., 8.)]);
            line(&[(-4., 8.), (4., 8.)]);
        }
        2 => {
            line(&[(-8., -3.), (0., -7.), (8., -3.), (0., 1.), (-8., -3.)]);
            for y in [0.5, 4.] {
                line(&[(-8., y), (0., y + 4.), (8., y)]);
            }
        }
        3 => {
            square(-7., 0., 7., 7.);
            line(&[(0., -7.), (7., -7.), (7., 0.)]);
            line(&[(7., -7.), (1., -1.)]);
        }
        4 => {
            square(-4., -4., 12., 11.);
            line(&[(-8., 3.), (-8., -8.), (5., -8.)]);
        }
        5 => {
            let points = (0..=24)
                .map(|i| {
                    let a = 2.7 + i as f32 * 3.98 / 24.;
                    pt(8. * a.cos(), 8. * a.sin() + 2.)
                })
                .collect();
            p.add(Shape::line(points, s));
            line(&[(-2., 4.), (4., -2.)]);
        }
        6 => {
            square(-6., -6., 12., 12.);
            square(-2., -2., 4., 4.);
            for x in [-3., 3.] {
                for sign in [-1., 1.] {
                    line(&[(x, sign * 6.), (x, sign * 9.)]);
                    line(&[(sign * 6., x), (sign * 9., x)]);
                }
            }
        }
        7 => {
            ring(0., -4., 3.5);
            line(&[
                (-7., 7.),
                (-6., 4.),
                (-3., 2.),
                (3., 2.),
                (6., 4.),
                (7., 7.),
            ]);
        }
        8 => {
            for (x, y) in [(-3., -4.), (3., 4.)] {
                line(&[(-8., y), (x - 2., y)]);
                ring(x, y, 2.);
                line(&[(x + 2., y), (8., y)]);
            }
        }
        9 => line(&[
            (-9., 0.),
            (-5., 0.),
            (-2., -7.),
            (2., 7.),
            (5., 0.),
            (9., 0.),
        ]),
        10 => {
            ring(0., 1., 7.);
            line(&[(-2., -9.), (2., -9.)]);
            line(&[(0., -9.), (0., -6.)]);
            line(&[(5., -4.), (7., -6.)]);
            line(&[(0., 1.), (3., -2.)]);
        }
        _ => line(&[(-4., -6.), (6., 0.), (-4., 6.), (-4., -6.)]),
    }
}

pub fn coast(p: &Painter, r: Rect) {
    let p = &p.with_clip_rect(r.intersect(p.clip_rect()));
    let sx = r.width() / 920.;
    let sy = r.height() / 340.;
    let q = |x: f32, y: f32| r.min + vec2(x * sx, y * sy);
    let rect = |x, y, w, h, c| {
        p.rect_filled(
            Rect::from_min_size(q(x, y), vec2(w * sx, h * sy)),
            0,
            color(c),
        );
    };
    let line = |x, y, u, v, w, c| {
        p.line_segment([q(x, y), q(u, v)], Stroke::new(w * sy, color(c)));
    };
    // Thin palm leaflets can have near-parallel edges. Avoid oversized joins.
    let polygon = |pts: &[(f32, f32)], c| {
        let mut m = Mesh::default();
        for &(x, y) in pts {
            m.colored_vertex(q(x, y), color(c));
        }
        for i in 2..pts.len() as u32 {
            m.add_triangle(0, i - 1, i);
        }
        p.add(Shape::mesh(m));
    };
    let mut seed = 187u32;
    let mut rand = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 16) as f32 / 65536.
    };
    for (y, end, a, b) in [
        (0., 88., 0x563193, 0xb354aa),
        (88., 167., 0xb354aa, 0xff819b),
        (167., 218., 0xff819b, 0xffb58e),
        (218., 284., 0xb55995, 0x522e6b),
        (284., 340., 0x522e6b, 0x1a1529),
    ] {
        strip(
            p,
            Rect::from_min_max(q(0., y), q(920., end)),
            [color(a), color(a), color(b), color(b)],
        );
    }
    for _ in 0..56 {
        let x = rand() * 940.;
        let y = 18. + rand() * 165.;
        let w = 12. + rand() * 112.;
        let h = rand() * 4.;
        polygon(
            &[
                (x - w, y + 3.),
                (x, y - h),
                (x + w * 0.65, y - 3.),
                (x + 10., y + 1.),
            ],
            if y < 80. {
                0xaf59ab
            } else if y < 140. {
                0xff8eab
            } else {
                0xffb098
            },
        );
    }
    p.circle_filled(q(603., 162.), 54. * sx.min(sy), color(0xffdab0));
    for (y, w) in [(170., 68.), (183., 58.), (190., 66.), (201., 50.)] {
        rect(603. - w, y, w * 2., 1.8, 0xffa08c);
    }
    // Distant towers, then the darker waterfront.
    for layer in 0..2 {
        let mut x = 272.;
        while x < 940. {
            let w = 8. + rand() * if layer == 0 { 14. } else { 27. };
            let t = ((x - 617.0_f32).abs() / 186.).min(1.);
            let mut height = 6. + rand() * (28. + t * 118.);
            if layer == 1 {
                height *= 0.68;
            }
            let y = 218. - height;
            let wall = if layer == 0 { 0x924e88 } else { 0x402955 };
            let face = if layer == 0 { 0xb65a8a } else { 0x64376d };
            rect(x, y, w, height, wall);
            rect(x, y, w * 0.23, height, face);
            if height > 42. {
                rect(x + 2., y - 5., w - 5., 6., wall);
                line(x + 6., y - 5., x + 6., y - 14., 1., wall);
                for i in 1..(height / 5.) as i32 {
                    let py = y + i as f32 * 5.;
                    if rand() > 0.5 {
                        rect(x + 2., py, w - 5., 1., face);
                    }
                    if rand() > 0.53 {
                        rect(x + rand() * (w - 5.), py, 3., 1.4, 0xffab98);
                    }
                }
            }
            x += w + rand() * 5.;
        }
    }
    rect(0., 216., 920., 3., 0x372544);
    for _ in 0..340 {
        let y = rand() * 84.;
        let x = 315. + rand() * 600.;
        let c = if (x - 603.).abs() < rand() * 72. {
            0xffb6a2
        } else if rand() > 0.6 {
            0xc06093
        } else {
            0x703e7a
        };
        rect(x, 220. + y, rand() * 22. + 4., 0.6 + rand() * 1.25, c);
    }
    // A low causeway and its piers narrow towards the opposite shore.
    for i in 0..20 {
        let x = 360. + i as f32 * 30.;
        let y = 228. - (x - 360.) * 0.036;
        rect(x, y, 4., 20., 0x372347);
        line(x, y, x, y - 9., 1., 0x382244);
        rect(x, y - 10., 2., 1.3, 0xffceac);
    }
    polygon(
        &[(300., 229.), (940., 205.), (940., 210.), (300., 233.)],
        0x342043,
    );
    // Palm leaves are tapered, with individually cut leaflets.
    let palm = |x: f32, y: f32, size: f32, lean: f32, c: u32| {
        polygon(
            &[
                (x - 3. * size, y),
                (x + 3. * size, y),
                (x + lean + 10. * size, 345.),
                (x + lean - 10. * size, 345.),
            ],
            c,
        );
        for i in 0..12 {
            let a = i as f32 * 2.39996;
            let reach = (45. + 36. * a.cos().abs()) * size;
            let bend = (0.45 + 0.29 * (a * 3.4).sin()) * size;
            let pos = |t: f32| {
                (
                    x + reach * a.cos() * t,
                    y + reach * a.sin() * t * 0.84 + 48. * bend * t * t,
                )
            };
            for j in 0..18 {
                let t = j as f32 / 18.;
                let (u, v) = pos(t);
                let (u2, v2) = pos(t + 1. / 18.);
                line(u, v, u2, v2, ((1. - t) * 3.2 + 0.45) * size, c);
                let l = (0.14 + (t * 3.14).sin()) * size * (12. + 5. * (j as f32 * 5.).sin());
                for sign in [-1., 1.] {
                    polygon(
                        &[
                            (u, v),
                            (u2, v2),
                            (
                                u + l * (a.cos() * 0.8 - sign * a.sin() * 0.56),
                                v + l * (0.62 + sign * a.cos() * 0.7),
                            ),
                        ],
                        c,
                    );
                }
            }
        }
    };
    palm(413., 115., 0.82, -29., 0x32203e);
    palm(858., 60., 1.67, 52., 0x160f28);
    palm(778., 129., 0.87, 42., 0x241733);
    palm(918., 140., 0.82, 10., 0x160f28);
    polygon(
        &[(0., 270.), (920., 288.), (920., 350.), (0., 350.)],
        0x14101f,
    );
    line(0., 262., 920., 276., 3., 0x241630);
    for i in 0..15 {
        let x = i as f32 * 68.;
        line(x, 262. + x * 0.015, x, 287., 4., 0x241630);
    }
    // Parked fastback, side silhouette with a ribbon of sunset on its roof.
    polygon(
        &[
            (502., 290.),
            (522., 267.),
            (569., 261.),
            (619., 235.),
            (673., 232.),
            (729., 254.),
            (782., 263.),
            (797., 294.),
            (780., 300.),
            (515., 300.),
        ],
        0x120f20,
    );
    polygon(
        &[(584., 260.), (621., 238.), (670., 236.), (716., 256.)],
        0x663963,
    );
    polygon(
        &[(640., 237.), (646., 237.), (651., 259.), (642., 259.)],
        0x181020,
    );
    polygon(
        &[(504., 288.), (524., 267.), (769., 262.), (737., 269.)],
        0x532846,
    );
    line(566., 261., 619., 235., 2., 0xf890ad);
    line(619., 235., 673., 232., 1.6, 0xffb89e);
    line(673., 232., 729., 254., 1.4, 0xf78499);
    for x in [554., 741.] {
        p.circle_filled(q(x, 293.), 22. * sy, color(0x0d0b16));
        p.circle_stroke(q(x, 293.), 15. * sy, Stroke::new(2_f32, color(0x5e3457)));
        p.circle_filled(q(x, 293.), 9. * sy, color(0x261932));
    }
    line(763., 269., 786., 271., 4., 0xff4779);
    line(763., 275., 789., 277., 2., 0xfe5a83);
    line(507., 281., 531., 274., 2., 0xffcdac);
    line(744., 316., 805., 316., 1.5, 0x7d305a);
    line(500., 318., 759., 319., 1., 0x362139);
    let dark = Color32::from_rgb(18, 15, 26);
    let shade = Color32::from_rgba_unmultiplied(18, 15, 26, 215);
    strip(
        p,
        Rect::from_min_max(r.min, q(328., 340.)),
        [dark, shade, shade, dark],
    );
    strip(
        p,
        Rect::from_min_max(q(328., 0.), q(564., 340.)),
        [shade, Color32::TRANSPARENT, Color32::TRANSPARENT, shade],
    );
    strip(
        p,
        Rect::from_min_max(q(0., 300.), r.max),
        [Color32::TRANSPARENT, Color32::TRANSPARENT, INK, INK],
    );
}
