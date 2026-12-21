//! Le diagramme des relations d'une base : une boîte par table, un trait par clé étrangère.

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use rsdev_core::database::{Placed, Relation};

const BOX_WIDTH: f32 = 180.;
const HEADER: f32 = 28.;
const LINE: f32 = 20.;
const GAP_X: f32 = 80.;
const GAP_Y: f32 = 28.;
const MARGIN: f32 = 24.;

/// Ce qu'on sait d'une base pour la dessiner.
#[derive(Clone, Default)]
pub struct Diagram {
    pub placed: Vec<Placed>,
    pub relations: Vec<Relation>,
}

/// Les colonnes qui comptent dans une table : celles qui référencent ou sont référencées.
fn columns_of(table: &str, relations: &[Relation]) -> Vec<(String, bool)> {
    let mut columns: Vec<(String, bool)> = Vec::new();
    for r in relations {
        if r.from_table == table && !columns.iter().any(|(c, _)| *c == r.from_column) {
            columns.push((r.from_column.clone(), true));
        }
        if r.to_table == table
            && !r.to_column.is_empty()
            && !columns.iter().any(|(c, _)| *c == r.to_column)
        {
            columns.push((r.to_column.clone(), false));
        }
    }
    columns
}

fn box_height(columns: usize) -> f32 {
    HEADER + LINE * columns.max(1) as f32 + 6.
}

/// La position (coin haut gauche) et la hauteur de chaque boîte.
fn geometry(diagram: &Diagram) -> (Vec<(f32, f32, f32)>, f32, f32) {
    let layers = diagram
        .placed
        .iter()
        .map(|p| p.layer)
        .max()
        .map_or(0, |m| m + 1);
    let mut tops = vec![MARGIN; layers];
    let mut out = vec![(0., 0., 0.); diagram.placed.len()];
    // Les boîtes d'une colonne s'empilent dans l'ordre de leur ligne.
    let mut order: Vec<usize> = (0..diagram.placed.len()).collect();
    order.sort_by_key(|&i| (diagram.placed[i].layer, diagram.placed[i].row));
    let mut height = MARGIN;
    for i in order {
        let p = &diagram.placed[i];
        let h = box_height(columns_of(&p.table, &diagram.relations).len());
        let x = MARGIN + p.layer as f32 * (BOX_WIDTH + GAP_X);
        out[i] = (x, tops[p.layer], h);
        tops[p.layer] += h + GAP_Y;
        height = height.max(tops[p.layer]);
    }
    let width = MARGIN * 2. + layers as f32 * BOX_WIDTH + layers.saturating_sub(1) as f32 * GAP_X;
    (out, width.max(1.), height + MARGIN)
}

pub fn render(diagram: &Diagram, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (border, background, muted, primary, foreground) = (
        theme.border,
        theme.secondary,
        theme.muted_foreground,
        theme.primary,
        theme.foreground,
    );
    let (geometry, width, height) = geometry(diagram);
    let column_y = |table: &str, column: &str| -> Option<(f32, f32, f32)> {
        let ix = diagram.placed.iter().position(|p| p.table == table)?;
        let (x, y, _) = geometry[ix];
        let columns = columns_of(table, &diagram.relations);
        let at = columns.iter().position(|(c, _)| c == column).unwrap_or(0);
        Some((x, y + HEADER + LINE * at as f32 + LINE / 2., BOX_WIDTH))
    };
    // Les traits : de la colonne qui référence à la colonne référencée, du côté qui se fait face.
    let links: Vec<(Point<Pixels>, Point<Pixels>)> = diagram
        .relations
        .iter()
        .filter_map(|r| {
            let (fx, fy, fw) = column_y(&r.from_table, &r.from_column)?;
            let (tx, ty, tw) = column_y(&r.to_table, &r.to_column)?;
            let (from, to) = if tx >= fx + fw {
                (point(px(fx + fw), px(fy)), point(px(tx), px(ty)))
            } else if tx + tw <= fx {
                (point(px(fx), px(fy)), point(px(tx + tw), px(ty)))
            } else {
                // Même colonne : on passe par la gauche des deux boîtes.
                (point(px(fx), px(fy)), point(px(tx), px(ty)))
            };
            Some((from, to))
        })
        .collect();
    let lines = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (from, to) in &links {
                let (a, b) = (bounds.origin + *from, bounds.origin + *to);
                // Une courbe de Bézier cubique, tangente à l'horizontale aux deux bouts.
                let dx = (b.x - a.x).abs().max(px(40.)) * 0.5;
                let sign = if b.x >= a.x { 1. } else { -1. };
                let (c1, c2) = (point(a.x + dx * sign, a.y), point(b.x - dx * sign, b.y));
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(a);
                for step in 1..=20 {
                    let t = step as f32 / 20.;
                    let u = 1. - t;
                    let at = |p0: Pixels, p1: Pixels, p2: Pixels, p3: Pixels| {
                        p0 * (u * u * u)
                            + p1 * (3. * u * u * t)
                            + p2 * (3. * u * t * t)
                            + p3 * (t * t * t)
                    };
                    path.line_to(point(at(a.x, c1.x, c2.x, b.x), at(a.y, c1.y, c2.y, b.y)));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, primary);
                }
                for end in [a, b] {
                    let dot = Bounds::centered_at(end, size(px(6.), px(6.)));
                    window.paint_quad(fill(dot, primary).corner_radii(px(3.)));
                }
            }
        },
    )
    .absolute()
    .size_full();
    let boxes = diagram.placed.iter().zip(&geometry).map(|(p, &(x, y, h))| {
        let columns = columns_of(&p.table, &diagram.relations);
        v_flex()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(BOX_WIDTH))
            .h(px(h))
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(background)
            .overflow_hidden()
            .child(
                h_flex()
                    .h(px(HEADER))
                    .px_2()
                    .items_center()
                    .border_b_1()
                    .border_color(border)
                    .text_color(foreground)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(p.table.clone()),
            )
            .when(columns.is_empty(), |d| {
                d.child(
                    h_flex()
                        .h(px(LINE))
                        .px_2()
                        .items_center()
                        .text_xs()
                        .text_color(muted)
                        .child("sans relation"),
                )
            })
            .children(columns.into_iter().map(|(name, foreign)| {
                h_flex()
                    .h(px(LINE))
                    .px_2()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(foreground)
                    .child(name)
                    .child(
                        div()
                            .text_color(muted)
                            .child(if foreign { "réfère" } else { "clé" }),
                    )
            }))
    });
    div().id("diagram").size_full().overflow_scroll().child(
        div()
            .relative()
            .w(px(width))
            .h(px(height))
            .child(lines)
            .children(boxes),
    )
}
