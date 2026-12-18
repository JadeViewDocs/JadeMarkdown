use super::*;
use accesskit::{
    ActionRequest, Node, NodeId, TextPosition, TextSelection, Toggled, TreeId, TreeInfo, TreeUpdate,
};
use accesskit_consumer::Tree;
use std::sync::Arc;
use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::SAFEARRAY,
            Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound},
        },
        UI::Accessibility::*,
    },
    core::{IUnknown, Interface},
};

use crate::{
    context::{ActionHandlerNoMut, Context},
    window_handle::WindowHandle,
};

struct NoAction;

impl ActionHandlerNoMut for NoAction {
    fn do_action(&self, _: ActionRequest) {}
}

const DOCUMENT: NodeId = NodeId(1);
const INTRO: NodeId = NodeId(2);
const UNCHECKED: NodeId = NodeId(3);
const FIRST: NodeId = NodeId(4);
const SECOND: NodeId = NodeId(5);
const CHECKED: NodeId = NodeId(6);
const THIRD: NodeId = NodeId(7);
const PLAIN: NodeId = NodeId(8);

fn run(value: &str) -> Node {
    let mut node = Node::new(Role::TextRun);
    node.set_character_lengths(
        value
            .chars()
            .map(|c| c.len_utf8() as u8)
            .collect::<Vec<_>>(),
    );
    node.set_word_starts(vec![0]);
    node.set_value(value);
    node
}

fn checkbox(label: &str, checked: Toggled, runs: Vec<NodeId>) -> Node {
    let mut node = Node::new(Role::CheckBox);
    node.set_label(label);
    node.set_toggled(checked);
    node.set_read_only();
    node.set_children(runs);
    node
}

fn new_context(role: Role, single: bool) -> Arc<Context> {
    let mut document = Node::new(role);
    let box_a = checkbox("Not done", Toggled::False, vec![FIRST, SECOND]);
    let box_b = checkbox("Done", Toggled::True, vec![THIRD]);
    let mut intro = Node::new(Role::Paragraph);
    intro.set_children(vec![PLAIN]);
    let mut nodes = vec![
        (UNCHECKED, box_a),
        (FIRST, run("Not ")),
        (SECOND, run("done\n")),
    ];
    if single {
        document.set_children(vec![UNCHECKED]);
    } else {
        document.set_children(vec![INTRO, UNCHECKED, CHECKED]);
        nodes.extend([
            (INTRO, intro),
            (PLAIN, run("Nested list \u{1fab4}\n")),
            (CHECKED, box_b),
            (THIRD, run("Done\n")),
        ]);
    }
    document.set_text_selection(TextSelection {
        anchor: TextPosition {
            node: FIRST,
            character_index: 0,
        },
        focus: TextPosition {
            node: FIRST,
            character_index: 3,
        },
    });
    nodes.push((DOCUMENT, document));
    let tree = Tree::new(
        TreeUpdate {
            nodes,
            tree: Some(TreeInfo::new(DOCUMENT)),
            tree_id: TreeId::ROOT,
            focus: DOCUMENT,
        },
        false,
    );
    Context::new(
        WindowHandle(HWND::default()),
        tree,
        Arc::new(NoAction),
        false,
    )
}

fn provider(context: &Arc<Context>, node: NodeId) -> IRawElementProviderSimple {
    let id = context
        .read_tree()
        .state()
        .node_by_tree_local_id(node, TreeId::ROOT)
        .unwrap()
        .id();
    context.get_or_create_platform_node(id).into_interface()
}

fn text_provider(provider: &IRawElementProviderSimple) -> ITextProvider {
    unsafe {
        provider
            .GetPatternProvider(UIA_TextPatternId)
            .unwrap()
            .cast()
            .unwrap()
    }
}

struct Array(*mut SAFEARRAY);
impl Array {
    fn interfaces<T: Interface>(&self) -> Vec<T> {
        unsafe {
            let lb = SafeArrayGetLBound(self.0, 1).unwrap();
            let ub = SafeArrayGetUBound(self.0, 1).unwrap();
            (lb..=ub)
                .map(|i| {
                    let mut item: Option<IUnknown> = None;
                    SafeArrayGetElement(self.0, &i, std::ptr::addr_of_mut!(item).cast()).unwrap();
                    item.unwrap().cast().unwrap()
                })
                .collect()
        }
    }
}
impl Drop for Array {
    fn drop(&mut self) {
        unsafe { SafeArrayDestroy(self.0).unwrap() }
    }
}

fn children_of(range: &ITextRangeProvider) -> Vec<IRawElementProviderSimple> {
    Array(unsafe { range.GetChildren().unwrap() }).interfaces()
}

#[test]
fn text_and_checkbox_state_in_document_reading_order() {
    let context = new_context(Role::Document, false);
    let doc = provider(&context, DOCUMENT);
    let text = text_provider(&doc);
    unsafe {
        let whole = text.DocumentRange().unwrap();
        assert_eq!(
            whole.GetText(-1).unwrap().to_string(),
            "Nested list \u{1fab4}\nNot done\nDone\n"
        );
        assert_eq!(whole.GetEnclosingElement().unwrap(), doc);
        let objects = children_of(&whole);
        assert_eq!(
            objects,
            [provider(&context, UNCHECKED), provider(&context, CHECKED)]
        );
        for ((label, expected), child) in
            [("Not done\n", ToggleState_Off), ("Done\n", ToggleState_On)]
                .into_iter()
                .zip(objects)
        {
            let toggle: IToggleProvider = child
                .GetPatternProvider(UIA_TogglePatternId)
                .unwrap()
                .cast()
                .unwrap();
            assert_eq!(toggle.ToggleState().unwrap(), expected);
            let range = text.RangeFromChild(&child).unwrap();
            assert_eq!(range.GetText(-1).unwrap().to_string(), label);
            assert_eq!(range.GetEnclosingElement().unwrap(), child);
            assert!(children_of(&range).is_empty(), "not a child of itself");
        }
        let selection = Array(text.GetSelection().unwrap()).interfaces::<ITextRangeProvider>();
        assert_eq!(selection.len(), 1);
        assert_eq!(selection[0].GetText(-1).unwrap().to_string(), "Not");
        assert!(children_of(&selection[0]).is_empty());
        assert_eq!(
            selection[0].GetEnclosingElement().unwrap(),
            provider(&context, UNCHECKED)
        );
    }
}

#[test]
fn partial_overlap_boundaries_caret_and_foreign_provider() {
    let context = new_context(Role::Document, false);
    let foreign = new_context(Role::Document, false);
    let text = text_provider(&provider(&context, DOCUMENT));
    let unchecked = provider(&context, UNCHECKED);
    unsafe {
        let whole = text.DocumentRange().unwrap();
        let child = text.RangeFromChild(&unchecked).unwrap();
        let prior = whole.Clone().unwrap();
        prior
            .MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                &child,
                TextPatternRangeEndpoint_Start,
            )
            .unwrap();
        assert!(children_of(&prior).is_empty(), "end is exclusive");
        let cross = prior.Clone().unwrap();
        assert_eq!(
            cross
                .MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, 3)
                .unwrap(),
            3
        );
        assert_eq!(children_of(&cross), [unchecked.clone()]);
        let caret = child.Clone().unwrap();
        caret
            .MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                &child,
                TextPatternRangeEndpoint_Start,
            )
            .unwrap();
        assert!(children_of(&caret).is_empty());
        assert_eq!(caret.GetEnclosingElement().unwrap(), unchecked);
        assert!(text.RangeFromChild(&provider(&foreign, UNCHECKED)).is_err());
        assert!(text.RangeFromChild(&provider(&context, INTRO)).is_err());
    }
}

#[test]
fn single_checkbox_and_non_document_text_providers() {
    let context = new_context(Role::Document, true);
    let doc = provider(&context, DOCUMENT);
    let checkbox = provider(&context, UNCHECKED);
    let text = text_provider(&doc);
    unsafe {
        let whole = text.DocumentRange().unwrap();
        assert_eq!(whole.GetEnclosingElement().unwrap(), doc);
        assert_eq!(children_of(&whole), [checkbox.clone()]);
        let child = text.RangeFromChild(&checkbox).unwrap();
        assert_eq!(child.GetEnclosingElement().unwrap(), checkbox);
        assert!(children_of(&child).is_empty());
    }
    let ordinary = new_context(Role::MultilineTextInput, true);
    let input = provider(&ordinary, DOCUMENT);
    let text = text_provider(&input);
    unsafe {
        let range = text.DocumentRange().unwrap();
        assert_eq!(range.GetEnclosingElement().unwrap(), input);
        assert!(children_of(&range).is_empty());
    }
}

#[test]
fn sequential_ranges_keep_quote_heading_and_list_semantics() {
    use accesskit::ListStyle;
    use windows::Win32::System::Variant::VariantToInt32;

    let mut document = Node::new(Role::Document);
    document.set_children(vec![INTRO, UNCHECKED, CHECKED]);
    let mut heading = Node::new(Role::Heading);
    heading.set_level(1);
    heading.set_children(vec![FIRST]);
    let mut quote = Node::new(Role::Blockquote);
    quote.set_children(vec![PLAIN]);
    let mut quote_text = Node::new(Role::Label);
    quote_text.set_value("Quoted source");
    quote_text.set_children(vec![SECOND]);
    let mut ordered = Node::new(Role::ListItem);
    ordered.set_list_style(ListStyle::Numeric);
    ordered.set_children(vec![THIRD]);
    let tree = Tree::new(
        TreeUpdate {
            nodes: vec![
                (DOCUMENT, document),
                (INTRO, heading),
                (FIRST, run("Heading\n")),
                (UNCHECKED, quote),
                (PLAIN, quote_text),
                (SECOND, run("Quoted source\n")),
                (CHECKED, ordered),
                (THIRD, run("First item\n")),
            ],
            tree: Some(TreeInfo::new(DOCUMENT)),
            tree_id: TreeId::ROOT,
            focus: DOCUMENT,
        },
        false,
    );
    let context = Context::new(
        WindowHandle(HWND::default()),
        tree,
        Arc::new(NoAction),
        false,
    );
    let text = text_provider(&provider(&context, DOCUMENT));
    unsafe {
        let heading = provider(&context, INTRO);
        assert_eq!(
            VariantToInt32(
                &heading
                    .GetPropertyValue(UIA_HeadingLevelPropertyId)
                    .unwrap()
            )
            .unwrap(),
            HeadingLevel2.0
        );
        let doc = provider(&context, DOCUMENT);
        let doc_fragment: IRawElementProviderFragment = doc.cast().unwrap();
        let quote = provider(&context, PLAIN);
        let first = doc_fragment.Navigate(NavigateDirection_FirstChild).unwrap();
        let second = first.Navigate(NavigateDirection_NextSibling).unwrap();
        let third = second.Navigate(NavigateDirection_NextSibling).unwrap();
        assert_eq!(first.cast::<IRawElementProviderSimple>().unwrap(), heading);
        assert_eq!(second.cast::<IRawElementProviderSimple>().unwrap(), quote);
        assert_eq!(
            third.cast::<IRawElementProviderSimple>().unwrap(),
            provider(&context, CHECKED)
        );
        assert!(
            third.Navigate(NavigateDirection_NextSibling).is_err(),
            "no duplicate quote stop"
        );
        assert_eq!(
            second.Navigate(NavigateDirection_Parent).unwrap(),
            doc_fragment
        );
        let whole = text.DocumentRange().unwrap();
        assert_eq!(whole.GetEnclosingElement().unwrap(), doc);
        assert_eq!(
            whole.GetText(-1).unwrap().to_string(),
            "Heading\nQuoted source\nFirst item\n"
        );
        let range = whole.Clone().unwrap();
        range.ExpandToEnclosingUnit(TextUnit_Paragraph).unwrap();
        for (index, (text, expected)) in [
            ("Heading\n", StyleId_Heading2),
            ("Quoted source\n", StyleId_Quote),
            ("First item\n", StyleId_NumberedList),
        ]
        .into_iter()
        .enumerate()
        {
            if index > 0 {
                assert_eq!(range.Move(TextUnit_Paragraph, 1).unwrap(), 1);
            }
            assert_eq!(range.GetText(-1).unwrap().to_string(), text);
            let style = range.GetAttributeValue(UIA_StyleIdAttributeId).unwrap();
            assert_eq!(VariantToInt32(&style).unwrap(), expected.0);
            if expected == StyleId_Quote {
                assert_eq!(range.GetEnclosingElement().unwrap(), quote);
                assert!(children_of(&range).is_empty());
            }
        }
        let quote = text_provider(&provider(&context, PLAIN));
        assert_eq!(
            quote
                .DocumentRange()
                .unwrap()
                .GetText(-1)
                .unwrap()
                .to_string(),
            "Quoted source\n"
        );
    }
}

#[test]
fn visible_and_buffered_text_ranges_scroll_through_native_uia_contract() {
    use accesskit::{Action, ActionData, Rect, ScrollHint, ScrollUnit};

    #[derive(Default)]
    struct Actions(std::sync::Mutex<Vec<ActionRequest>>);
    impl ActionHandlerNoMut for Actions {
        fn do_action(&self, request: ActionRequest) {
            self.0.lock().unwrap().push(request);
        }
    }
    fn tree(y: f64) -> Tree {
        let mut doc = Node::new(Role::Document);
        doc.set_bounds(Rect::new(0.0, 0.0, 300.0, 98.0));
        doc.set_children(vec![FIRST, INTRO, THIRD]);
        doc.set_scroll_y_min(0.0);
        doc.set_scroll_y_max(300.0);
        doc.set_scroll_y(y);
        let mut table = Node::new(Role::Table);
        table.set_children(vec![UNCHECKED]);
        let mut header = Node::new(Role::ColumnHeader);
        header.set_children(vec![SECOND]);
        let mut nodes = vec![(DOCUMENT, doc), (INTRO, table), (UNCHECKED, header)];
        for (id, text, top) in [
            (FIRST, "First screen\n", 10.0),
            (SECOND, "First table header\n", 120.0),
            (THIRD, "DOCUMENT-END\n", 170.0),
        ] {
            let mut run = run(text);
            run.set_bounds(Rect::new(5.0, top - y, 200.0, top + 16.0 - y));
            run.set_text_direction(accesskit::TextDirection::LeftToRight);
            let lengths = run.character_lengths().len();
            run.set_character_positions((0..lengths).map(|i| i as f32 * 8.0).collect::<Vec<_>>());
            run.set_character_widths(vec![8.0; lengths]);
            nodes.push((id, run));
        }
        Tree::new(
            TreeUpdate {
                nodes,
                tree: Some(TreeInfo::new(DOCUMENT)),
                tree_id: TreeId::ROOT,
                focus: DOCUMENT,
            },
            false,
        )
    }
    let actions = Arc::new(Actions::default());
    let context = Context::new(
        WindowHandle(unsafe { windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow() }),
        tree(0.0),
        actions.clone(),
        false,
    );
    let doc = provider(&context, DOCUMENT);
    let text = text_provider(&doc);
    unsafe {
        let visible = Array(text.GetVisibleRanges().unwrap()).interfaces::<ITextRangeProvider>();
        assert_eq!(visible.len(), 1);
        assert_eq!(
            visible[0].GetText(-1).unwrap().to_string(),
            "First screen\n"
        );
        let range = visible[0].Clone().unwrap();
        assert_eq!(range.Move(TextUnit_Paragraph, 1).unwrap(), 1);
        assert_eq!(
            range.GetText(-1).unwrap().to_string(),
            "First table header\n"
        );
        assert!(
            range.GetBoundingRectangles().unwrap().is_null(),
            "unseen text must not paint a UIA highlight"
        );
        range.ScrollIntoView(true).unwrap();
        let action = actions.0.lock().unwrap().pop().unwrap();
        assert_eq!(action.action, Action::ScrollIntoView);
        assert_eq!(action.target_node, SECOND);
        assert_eq!(
            action.data,
            Some(ActionData::ScrollHint(ScrollHint::TopEdge))
        );

        // Presentation retains the original source-backed run IDs.
        *context.tree.write().unwrap() = tree(110.0);
        assert_eq!(
            range.GetText(-1).unwrap().to_string(),
            "First table header\n"
        );
        let rectangles = range.GetBoundingRectangles().unwrap();
        assert!(!rectangles.is_null(), "show geometry after reveal");
        // The array contains f64 coordinates, not COM objects. The safe-array
        // guard releases either representation.
        let _rectangles = Array(rectangles);
        assert_eq!(range.Move(TextUnit_Paragraph, 1).unwrap(), 1);
        assert_eq!(range.GetText(-1).unwrap().to_string(), "DOCUMENT-END\n");

        let scroll: IScrollProvider = doc
            .GetPatternProvider(UIA_ScrollPatternId)
            .unwrap()
            .cast()
            .unwrap();
        assert!(scroll.VerticallyScrollable().unwrap().as_bool());
        assert!(!scroll.HorizontallyScrollable().unwrap().as_bool());
        assert!((scroll.VerticalScrollPercent().unwrap() - 36.6667).abs() < 0.01);
        scroll
            .Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement)
            .unwrap();
        assert_eq!(
            actions.0.lock().unwrap().pop().unwrap().data,
            Some(ActionData::ScrollUnit(ScrollUnit::Item))
        );
        scroll
            .SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0)
            .unwrap();
        let action = actions.0.lock().unwrap().pop().unwrap();
        assert_eq!(
            action.data,
            Some(ActionData::SetScrollOffset(accesskit::Point::new(
                0.0, 300.0
            )))
        );
        assert!(
            scroll
                .SetScrollPercent(UIA_ScrollPatternNoScroll, f64::NAN)
                .is_err()
        );
    }
}

#[test]
fn cached_document_range_is_complete_and_does_not_depend_on_measured_nodes() {
    use crate::logical::{
        LogicalAction, LogicalDocument, LogicalProjection, LogicalRun, ReadingUnit,
    };
    use accesskit::Rect;
    use std::ops::Range;

    struct Source;
    let _ = Source;
    const LINES: [&str; 3] = [
        "First\n",
        "Second outside the viewport\n",
        "Last sentinel\n",
    ];
    impl LogicalDocument for Source {
        fn len(&self) -> i32 {
            LINES.iter().map(|line| line.len() as i32).sum()
        }
        fn text(&self, span: Range<i32>) -> Option<String> {
            Some(
                LINES
                    .concat()
                    .get(span.start as usize..span.end as usize)?
                    .to_owned(),
            )
        }
        fn unit(&self, offset: i32, unit: ReadingUnit) -> Option<Range<i32>> {
            if offset == self.len() {
                return Some(offset..offset);
            }
            if matches!(unit, ReadingUnit::Character) {
                return Some(offset..offset + 1);
            }
            let mut start = 0;
            for line in LINES {
                let end = start + line.len() as i32;
                if offset < end {
                    return Some(start..end);
                }
                start = end;
            }
            None
        }
        fn offset(&self, owner: [usize; 2], utf16: usize) -> Option<i32> {
            let before: usize = LINES.get(..owner[0])?.iter().map(|line| line.len()).sum();
            Some((before + utf16) as i32)
        }
    }

    fn tree_and_projection(
        source: Arc<dyn LogicalDocument>,
        index: usize,
        actions: Arc<std::sync::Mutex<Vec<LogicalAction>>>,
    ) -> (Tree, LogicalProjection) {
        let id = [FIRST, SECOND, THIRD][index];
        let mut doc = Node::new(Role::Document);
        doc.set_children(vec![id]);
        doc.set_bounds(Rect::new(0.0, 0.0, 220.0, 85.0));
        let mut line = run(LINES[index]);
        line.set_bounds(Rect::new(10.0, 5.0, 150.0, 18.0));
        let tree = Tree::new(
            TreeUpdate {
                nodes: vec![(DOCUMENT, doc), (id, line)],
                tree: Some(TreeInfo::new(DOCUMENT)),
                tree_id: TreeId::ROOT,
                focus: DOCUMENT,
            },
            false,
        );
        let frame = LogicalProjection::new(
            source,
            vec![LogicalRun {
                node: id,
                owner: [index, 0],
                utf16_base: 0,
                offsets: (0..=LINES[index].len()).collect::<Vec<_>>().into(),
            }],
            move |event| actions.lock().unwrap().push(event),
        );
        (tree, frame)
    }

    let source: Arc<dyn LogicalDocument> = Arc::new(Source);
    let actions = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (tree, initial) = tree_and_projection(source.clone(), 0, actions.clone());
    let context = Context::new(
        WindowHandle(HWND::default()),
        tree,
        Arc::new(NoAction),
        false,
    );
    *context.logical.write().unwrap() = Some(Arc::new(initial));
    let provider = text_provider(&provider(&context, DOCUMENT));
    unsafe {
        let cached = provider.DocumentRange().unwrap();
        assert_eq!(cached.GetText(-1).unwrap().to_string(), LINES.concat());
        assert_eq!(cached.GetText(1).unwrap().to_string(), "F");
        let paragraph = cached.Clone().unwrap();
        paragraph.ExpandToEnclosingUnit(TextUnit_Paragraph).unwrap();
        let visible =
            Array(provider.GetVisibleRanges().unwrap()).interfaces::<ITextRangeProvider>();
        assert!(paragraph.Compare(&visible[0]).unwrap().as_bool());
        assert_eq!(paragraph.Move(TextUnit_Paragraph, 1).unwrap(), 1);
        assert_eq!(paragraph.GetText(-1).unwrap().to_string(), LINES[1]);
        assert!(paragraph.GetBoundingRectangles().unwrap().is_null());
        paragraph.ScrollIntoView(true).unwrap();
        assert!(matches!(
            actions.lock().unwrap().pop(),
            Some(LogicalAction::Reveal {
                offset: 6,
                top: true
            })
        ));

        let (tree, next) = tree_and_projection(source.clone(), 2, actions.clone());
        *context.tree.write().unwrap() = tree;
        *context.logical.write().unwrap() = Some(Arc::new(next));
        assert_eq!(paragraph.GetText(-1).unwrap().to_string(), LINES[1]);
        assert_eq!(paragraph.Move(TextUnit_Paragraph, 1).unwrap(), 1);
        assert_eq!(paragraph.GetText(-1).unwrap().to_string(), LINES[2]);
        assert_eq!(cached.GetText(-1).unwrap().to_string(), LINES.concat());
        paragraph.Select().unwrap();
        assert!(
            matches!(actions.lock().unwrap().pop(), Some(LogicalAction::Select(ref span))
            if span.end == source.len())
        );

        let (tree, new) = tree_and_projection(Arc::new(Source), 0, actions);
        *context.tree.write().unwrap() = tree;
        *context.logical.write().unwrap() = Some(Arc::new(new));
        assert!(
            cached.GetText(-1).is_err(),
            "old document revision must not be reused"
        );
    }
}
