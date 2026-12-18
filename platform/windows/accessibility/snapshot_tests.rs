use super::super::{PresentedView, Request};
use super::*;
use super::super::DOCUMENT;
use crate::{
    skia::{surfaces, Color, Font, Image},
    ImageLoader, Renderer, Theme,
};
use std::{collections::HashMap, sync::Arc};

const PREVIEW: &str = include_str!("../../../examples/harmony-compare/preview.md");
const LINK: &str = "https://jade.run/";

struct SampleImage;
impl ImageLoader for SampleImage {
    fn load(&self, url: &str) -> Option<Image> {
        if url != "jade-preview.png" {
            return None;
        }
        let mut surface = surfaces::raster_n32_premul((48, 32))?;
        surface.canvas().clear(Color::BLUE);
        Some(surface.image_snapshot())
    }
}

fn preview_snapshot() -> TreeUpdate {
    let doc = crate::ReaderDocument::parse(PREVIEW);
    let renderer = Renderer::default().with_image_loader(Arc::new(SampleImage));
    let mut theme = Theme::light();
    theme.code_title.enabled = true;
    theme.code_copy.enabled = true;
    let layout = renderer.layout_reader(&doc, None, 760.0, &theme);
    let font = Font::default();
    let projection = Projection {
        offset: [0.0, 0.0],
        origin: [0.0, 0.0],
        extent: layout.size(),
        factor: 1.0,
        scroll_max: 0.0,
    };
    let mut state = State::default();
    assert!(matches!(
        state.receive(Request::Initialize, 1),
        crate::accessibility::windows::Effect::None
    ));
    state
        .present(
            PresentedView {
                layout: &layout,
                document: &doc,
                theme: &theme,
                first_block: 0,
                projection,
                copy_font: Some(&font),
            },
            1,
            1,
            "preview.md",
            None,
        )
        .expect("the screen-reader discovery request enables projected content")
}

fn tree(snapshot: &TreeUpdate) -> HashMap<NodeId, &Node> {
    snapshot
        .nodes
        .iter()
        .map(|(id, node)| (*id, node))
        .collect()
}

fn preorder<'a>(nodes: &HashMap<NodeId, &'a Node>, id: NodeId, output: &mut Vec<&'a Node>) {
    let node = nodes[&id];
    output.push(node);
    for &child in node.children() {
        preorder(nodes, child, output);
    }
}

fn quote_text() -> &'static str {
    PREVIEW
        .lines()
        .find_map(|line| line.strip_prefix("> "))
        .unwrap()
}

fn source_label(prefix: &str) -> &'static str {
    PREVIEW
        .lines()
        .find_map(|line| line.strip_prefix(prefix))
        .unwrap()
}

#[test]
fn windows_preview_projects_full_reading_and_control_order() {
    let snapshot = preview_snapshot();
    let nodes = tree(&snapshot);
    let mut order = Vec::new();
    preorder(&nodes, DOCUMENT, &mut order);
    let text: String = order
        .iter()
        .filter(|node| node.role() == Role::TextRun)
        .filter_map(|node| node.value())
        .collect();

    let expected = [
        "JadeMarkdown",
        source_label("    - "),
        source_label("- [ ] "),
        source_label("- [x] "),
        source_label("1. "),
        source_label("2. "),
        quote_text(),
        source_label("## "),
        "fn main()",
    ];
    let mut cursor = 0;
    for literal in expected {
        let at = text[cursor..]
            .find(literal)
            .unwrap_or_else(|| panic!("missing or out-of-order {literal:?} in {text:?}"));
        cursor += at + literal.len();
    }
    assert_eq!(
        text.matches(quote_text()).count(),
        1,
        "quote text occurs once"
    );

    let code_title = order
        .iter()
        .position(|node| node.role() == Role::Label && node.value() == Some("Rust"))
        .unwrap();
    let copy = order
        .iter()
        .position(|node| node.role() == Role::Button && node.label() == Some("Copy"))
        .unwrap();
    let code = order
        .iter()
        .position(|node| node.role() == Role::Code)
        .unwrap();
    assert!(
        code_title < copy && copy < code,
        "title, Copy and code body are separate semantic stops"
    );

    let headings: Vec<_> = order
        .iter()
        .filter(|node| node.role() == Role::Heading)
        .collect();
    assert_eq!(headings[0].level(), Some(0));
    assert_eq!(headings[1].level(), Some(1));

    let tasks: Vec<_> = order
        .iter()
        .filter(|node| node.role() == Role::CheckBox)
        .map(|node| (node.toggled(), node.is_read_only()))
        .collect();
    assert_eq!(
        tasks,
        [(Some(Toggled::False), true), (Some(Toggled::True), true)]
    );

    let nested = order
        .iter()
        .find(|node| node.role() == Role::ListItem && node.label() == Some(source_label("    - ")))
        .unwrap();
    assert_eq!(nested.level(), Some(1));
    let ordinal = order
        .iter()
        .find(|node| node.role() == Role::ListItem && node.label() == Some(source_label("1. ")))
        .unwrap();
    assert_eq!(ordinal.description(), Some("1."));

    let table = order
        .iter()
        .find(|node| node.role() == Role::Table)
        .unwrap();
    assert_eq!(
        (table.row_count(), table.column_count()),
        (Some(4), Some(3))
    );
    assert!(order
        .iter()
        .any(|node| node.role() == Role::ColumnHeader && node.row_index() == Some(0)));
    assert!(order
        .iter()
        .any(|node| node.role() == Role::Cell && node.column_index() == Some(1)));

    let image_alt = source_label("![").split_once(']').unwrap().0;
    assert!(order.iter().any(|node| node.role() == Role::Image
        && node.label() == Some(image_alt)
        && node.bounds().is_some()));
    let link_label = PREVIEW
        .lines()
        .find(|line| line.contains(LINK))
        .unwrap()
        .split_once(']')
        .unwrap()
        .0
        .trim_start_matches('[');
    assert!(order.iter().any(|node| node.role() == Role::Link
        && node.label() == Some(link_label)
        && node.supports_action(Action::Click)));
}

#[test]
fn windows_quote_has_a_single_readable_text_control() {
    let snapshot = preview_snapshot();
    let nodes = tree(&snapshot);
    let quote = nodes
        .values()
        .find(|node| node.role() == Role::Blockquote)
        .unwrap();
    assert_eq!(
        quote.label(),
        None,
        "a group name would duplicate its readable text"
    );
    let labels: Vec<_> = quote
        .children()
        .iter()
        .map(|id| nodes[id])
        .filter(|node| node.role() == Role::Label)
        .collect();
    assert_eq!(
        labels.len(),
        1,
        "the native content tree needs a readable static-text child"
    );
    assert_eq!(labels[0].value(), Some(quote_text()));
    assert!(labels[0]
        .children()
        .iter()
        .any(|id| nodes[id].role() == Role::TextRun));
}

#[test]
fn windows_text_range_reveal_aligns_measured_quote_and_rejects_old_revisions() {
    use crate::accessibility::windows::Effect;
    use accesskit::{ActionData, ActionRequest, ScrollHint};

    let markdown = format!(
        "# Start\n\nfirst\n\nsecond\n\nthird\n\n> Visible quote\n\n{}",
        "Tall document with room below the quote.\n\n".repeat(60),
    );
    let doc = crate::ReaderDocument::parse(&markdown);
    let theme = Theme::light();
    let layout = Renderer::default().layout_reader(&doc, None, 620.0, &theme);
    let projection = Projection {
        offset: [0.0, 20.0],
        origin: [0.0, 38.0],
        extent: [620.0, 310.0],
        factor: 1.25,
        scroll_max: layout.size()[1] - 310.0,
    };
    let mut state = State::default();
    state.receive(Request::Initialize, 22);
    let snapshot = state
        .present(
            PresentedView {
                layout: &layout,
                document: &doc,
                theme: &theme,
                first_block: 0,
                projection,
                copy_font: None,
            },
            22,
            1,
            "quote.md",
            None,
        )
        .unwrap();
    let (quote_run, node) = snapshot
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == Role::TextRun
                && node.value().is_some_and(|s| s.contains("Visible quote"))
        })
        .expect("quote needs a real source-backed range for native reveal");
    let bounds = node.bounds().unwrap();
    let logical = |client: f64| {
        (client as f32 - projection.origin[1]) / projection.factor + projection.offset[1]
    };
    let reveal = |target_node, hint| {
        Request::Action(ActionRequest {
            action: Action::ScrollIntoView,
            target_tree: TreeId::ROOT,
            target_node,
            data: Some(ActionData::ScrollHint(hint)),
        })
    };
    assert!(matches!(
        state.receive(reveal(*quote_run, ScrollHint::TopEdge), 22),
        Effect::ScrollTo(y) if (y - logical(bounds.y0)).abs() < 0.01
    ));
    assert!(matches!(
        state.receive(reveal(*quote_run, ScrollHint::BottomEdge), 22),
        Effect::ScrollTo(y) if (y - (logical(bounds.y1) - projection.extent[1]).max(0.0)).abs() < 0.01
    ));
    assert!(matches!(
        state.receive(reveal(*quote_run, ScrollHint::TopEdge), 23),
        Effect::None
    ));
}

#[test]
fn windows_continuation_window_retains_source_range_ids_through_document_end() {
    use crate::accessibility::windows::Effect;
    use accesskit::{ActionData, ActionRequest, ScrollHint};
    let mut input = (0..28)
        .map(|i| format!("Reading line {i:02}\n\n"))
        .collect::<String>();
    input.push_str("WINDOWS-END-OF-DOCUMENT");
    let document = crate::ReaderDocument::parse(&input);
    let theme = Theme::light();
    let layout = Renderer::default().layout_reader(&document, None, 510.0, &theme);
    let height = 100.0;
    let mut projection = Projection {
        offset: [0.0, 0.0],
        origin: [0.0, 30.0],
        extent: [510.0, height],
        factor: 1.0,
        scroll_max: layout.size()[1] - height,
    };
    let mut state = State::default();
    state.receive(Request::Initialize, 51);
    let mut previous_run = None;
    let mut displayed_steps = 0;
    for frame in 1..40 {
        let snapshot = state
            .present(
                PresentedView {
                    layout: &layout,
                    document: &document,
                    theme: &theme,
                    first_block: 0,
                    projection,
                    copy_font: None,
                },
                51,
                frame,
                "window.md",
                None,
            )
            .unwrap();
        let visible_bottom = projection.origin[1] as f64 + height as f64;
        let runs: Vec<_> = snapshot
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::TextRun)
            .collect();
        assert!(
            runs.len() < 15,
            "projection must stay bounded outside the viewport"
        );
        if let Some(id) = previous_run {
            assert!(
                runs.iter().any(|(run, _)| *run == id),
                "the continued range must survive presentation"
            );
        }
        if runs.iter().any(|(_, node)| {
            node.value()
                .is_some_and(|text| text.contains("WINDOWS-END-OF-DOCUMENT"))
                && node
                    .bounds()
                    .is_some_and(|bounds| bounds.y0 < visible_bottom)
        }) {
            assert!(
                displayed_steps >= 4,
                "must exercise real viewport boundaries"
            );
            return;
        }
        let (target, _node) = runs
            .into_iter()
            .find(|(_, node)| {
                node.bounds()
                    .is_some_and(|bounds| bounds.y0 >= visible_bottom)
            })
            .expect("there must be a source-backed range past the current viewport");
        let request = Request::Action(ActionRequest {
            action: Action::ScrollIntoView,
            target_tree: TreeId::ROOT,
            target_node: *target,
            data: Some(ActionData::ScrollHint(ScrollHint::TopEdge)),
        });
        let Effect::ScrollTo(new_top) = state.receive(request, 51) else {
            panic!("the UIA TextRange scroll action must reveal the next source span");
        };
        assert!(new_top > projection.offset[1], "must advance towards end");
        projection.offset[1] = new_top;
        previous_run = Some(*target);
        displayed_steps += 1;
    }
    panic!("must reach the real document-end sentinel");
}
