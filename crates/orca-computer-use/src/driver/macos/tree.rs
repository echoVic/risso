use std::thread;
use std::time::{Duration, Instant};

use super::ax::AxElement;

use crate::{
    geometry::CaptureGeometry,
    observation::filter_elements,
    protocol::{DriverError, Element, TruncationReason},
};

// The table is retained for Task 7's stale checks and native actions.
#[allow(dead_code)]
pub(crate) struct ElementTable {
    pub pid: i32,
    pub window_id: u32,
    pub window_frame: [f64; 4],
    pub geometry: CaptureGeometry,
    /// Stable element ids paired with their entries; ids are never reused.
    pub entries: Vec<(u32, TableEntry)>,
    /// Process launch time when this table was built; a restart invalidates it.
    pub generation: u64,
}
#[allow(dead_code)]
pub(crate) struct TableEntry {
    pub element: AxElement,
    pub role: String,
    pub label: Option<String>,
    pub secure: bool,
    window_frame_control: bool,
}

const EMPTY_TREE_RETRY_BUDGET: Duration = Duration::from_secs(3);
const FULL_TREE_WALK_BUDGET: Duration = Duration::from_secs(10);

const ROLES: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXMenuButton",
    "AXComboBox",
    "AXTextField",
    "AXTextArea",
    "AXSlider",
    "AXIncrementor",
    "AXLink",
    "AXMenuItem",
    "AXDisclosureTriangle",
    "AXColorWell",
    "AXScrollArea",
    "AXTabGroup",
    "AXCell",
    "AXRow",
];

fn role_words(role: &str) -> String {
    let mut result = String::new();
    for (i, ch) in role.strip_prefix("AX").unwrap_or(role).chars().enumerate() {
        if i > 0 && ch.is_uppercase() {
            result.push(' ');
        }
        result.extend(ch.to_lowercase());
    }
    result
}

// A narrow traversal seam shares the production recursion with synthetic trees.
trait TreeNode: Clone {
    type Entry;
    fn is_content(entry: &Self::Entry) -> bool;
    fn retained(
        &self,
        geometry: CaptureGeometry,
        deadline: Instant,
    ) -> Result<Option<(Element, Self::Entry)>, DriverError>;
    fn children_until(&self, deadline: Instant) -> Result<Vec<Self>, DriverError>;
}

impl TreeNode for AxElement {
    type Entry = TableEntry;
    fn is_content(entry: &TableEntry) -> bool {
        !entry.window_frame_control
    }
    fn retained(
        &self,
        geometry: CaptureGeometry,
        deadline: Instant,
    ) -> Result<Option<(Element, TableEntry)>, DriverError> {
        // Each expression below starts at most one AX read, except position/size,
        // whose helper checks the same deadline between its two native reads.
        macro_rules! read {
            ($operation:expr) => {{
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                $operation?
            }};
        }
        let role = read!(self.optional_attribute_string("AXRole")).unwrap_or_default();
        let retained_role = ROLES.contains(&role.as_str());
        let subrole = read!(self.subrole());
        let secure = super::ax::secure_text_role(&role, &subrole);
        let window_frame_control = role == "AXButton"
            && matches!(
                subrole.as_deref(),
                Some("AXCloseButton" | "AXMinimizeButton" | "AXZoomButton" | "AXFullScreenButton")
            );
        let description = if role == "AXStaticText" || role == "AXImage" {
            read!(self.optional_attribute_string("AXDescription")).filter(|s| !s.is_empty())
        } else {
            None
        };
        let label = if retained_role || role == "AXStaticText" || role == "AXImage" {
            read!(self.label(Some(deadline)))
        } else {
            None
        };
        let value = if !secure && (retained_role || role == "AXStaticText" || role == "AXImage") {
            read!(self.optional_attribute_string("AXValue"))
        } else {
            None
        };
        if retained_role
            || ((role == "AXStaticText" || role == "AXImage")
                && (value.as_ref().is_some_and(|s| !s.is_empty()) || description.is_some()))
        {
            let Some(frame) = self.position_size_until(deadline)? else {
                return Ok(None);
            };
            let [x, y, width, height] = geometry.to_image(frame);
            // AX document frames include scrolled-off content. Report their
            // intersection with the captured image so coordinate targets are valid.
            let left = x.clamp(0, geometry.image_size.0 as i32);
            let top = y.clamp(0, geometry.image_size.1 as i32);
            let right = x
                .saturating_add(width)
                .clamp(left, geometry.image_size.0 as i32);
            let bottom = y
                .saturating_add(height)
                .clamp(top, geometry.image_size.1 as i32);
            let frame = [left, top, right - left, bottom - top];
            let element = Element {
                id: 0,
                depth: 0,
                role: role_words(&role),
                label: label.clone(),
                value,
                secure,
                frame,
            };
            let entry = TableEntry {
                element: self.clone(),
                role,
                label,
                secure,
                window_frame_control,
            };
            return Ok(Some((element, entry)));
        }
        Ok(None)
    }
    fn children_until(&self, deadline: Instant) -> Result<Vec<Self>, DriverError> {
        AxElement::children_until(self, deadline)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SecurityScan {
    Clean,
    SecurePresent,
    Incomplete,
}

trait SecurityTreeNode: TreeNode {
    fn security_role_until(&self, deadline: Instant) -> Result<Option<String>, DriverError>;
    fn security_subrole_until(
        &self,
        deadline: Instant,
    ) -> Result<super::ax::SubroleRead, DriverError>;
    fn security_children_until(&self, deadline: Instant) -> Result<Vec<Self>, DriverError>;
}

const SECURITY_SCAN_BUDGET: Duration = Duration::from_millis(750);
const SECURITY_SCAN_MAX_ELEMENTS: usize = 4096;

impl SecurityTreeNode for AxElement {
    fn security_role_until(&self, deadline: Instant) -> Result<Option<String>, DriverError> {
        self.security_string_until("AXRole", deadline)
    }
    fn security_subrole_until(
        &self,
        deadline: Instant,
    ) -> Result<super::ax::SubroleRead, DriverError> {
        AxElement::security_subrole_until(self, deadline)
    }
    fn security_children_until(&self, deadline: Instant) -> Result<Vec<Self>, DriverError> {
        AxElement::security_children_until(self, deadline, SECURITY_SCAN_MAX_ELEMENTS)
    }
}

pub(super) fn scan_security(window: Option<&AxElement>, action_deadline: Instant) -> SecurityScan {
    scan_security_until(
        window.cloned(),
        (Instant::now() + SECURITY_SCAN_BUDGET).min(action_deadline),
        SECURITY_SCAN_MAX_ELEMENTS,
    )
}

fn scan_security_until<N: SecurityTreeNode>(
    window: Option<N>,
    deadline: Instant,
    max_elements: usize,
) -> SecurityScan {
    use super::ax::{SubroleRead, secure_text_role};
    let Some(window) = window else {
        return SecurityScan::Incomplete;
    };
    let mut pending = vec![(window, 0)];
    let mut visited = 0;
    while let Some((node, depth)) = pending.pop() {
        visited += 1;
        if Instant::now() >= deadline || visited >= max_elements {
            return SecurityScan::Incomplete;
        }
        let Ok(role) = node.security_role_until(deadline) else {
            return SecurityScan::Incomplete;
        };
        if Instant::now() >= deadline {
            return SecurityScan::Incomplete;
        }
        let Ok(subrole) = node.security_subrole_until(deadline) else {
            return SecurityScan::Incomplete;
        };
        if Instant::now() >= deadline {
            return SecurityScan::Incomplete;
        }
        if secure_text_role(role.as_deref().unwrap_or_default(), &subrole) {
            return SecurityScan::SecurePresent;
        }
        if matches!(subrole, SubroleRead::Failure) || depth >= 30 {
            return SecurityScan::Incomplete;
        }
        let Ok(children) = node.security_children_until(deadline) else {
            return SecurityScan::Incomplete;
        };
        if Instant::now() >= deadline || pending.len() + children.len() >= max_elements - visited {
            return SecurityScan::Incomplete;
        }
        pending.extend(children.into_iter().map(|child| (child, depth + 1)));
    }
    SecurityScan::Clean
}

#[derive(Clone, Copy, Default)]
struct Depth {
    ax: u16,
    retained: u16,
}

struct WalkBudget {
    deadline: Instant,
    full_deadline: Instant,
    truncated: bool,
    reason: Option<TruncationReason>,
    subtrees: Vec<u32>,
}
impl WalkBudget {
    fn mark(&mut self, reason: TruncationReason) {
        self.truncated = true;
        if self.reason.is_none() {
            self.reason = Some(reason);
        }
    }
    fn incomplete(&mut self, reason: TruncationReason, parent: Option<u32>) {
        self.mark(reason);
        if let Some(id) = parent
            && !self.subtrees.contains(&id)
        {
            self.subtrees.push(id);
        }
    }
    fn expired(&mut self) -> bool {
        if Instant::now() >= self.deadline {
            self.mark(TruncationReason::Time);
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct WalkDetails {
    pub truncated: bool,
    pub reason: Option<TruncationReason>,
    pub subtrees: Vec<u32>,
}
fn walk<N: TreeNode>(
    element: N,
    depth: Depth,
    geometry: CaptureGeometry,
    deadline: Instant,
    elements: &mut Vec<Element>,
    entries: &mut Vec<N::Entry>,
) -> Result<WalkDetails, DriverError> {
    let mut budget = WalkBudget {
        deadline,
        full_deadline: Instant::now() + FULL_TREE_WALK_BUDGET,
        truncated: false,
        reason: None,
        subtrees: vec![],
    };
    walk_until(
        element,
        depth,
        geometry,
        &mut budget,
        elements,
        entries,
        None,
    )?;
    Ok(WalkDetails {
        truncated: budget.truncated,
        reason: budget.reason,
        subtrees: budget.subtrees,
    })
}
fn walk_until<N: TreeNode>(
    element: N,
    depth: Depth,
    geometry: CaptureGeometry,
    budget: &mut WalkBudget,
    elements: &mut Vec<Element>,
    entries: &mut Vec<N::Entry>,
    parent_id: Option<u32>,
) -> Result<(), DriverError> {
    if budget.expired() {
        budget.incomplete(TruncationReason::Time, parent_id);
        return Ok(());
    }
    let mut child_depth = Depth {
        ax: depth.ax + 1,
        retained: depth.retained,
    };
    let retained = match element.retained(geometry, budget.deadline) {
        Err(failure) if depth.ax > 0 && failure.kind == crate::protocol::ErrorKind::Stale => {
            budget.incomplete(TruncationReason::Unreadable, parent_id);
            return Ok(());
        }
        result => result?,
    };
    let mut nearest = parent_id;
    if let Some((mut retained, entry)) = retained {
        // Once real content appears, complete this walk with its independent budget.
        if N::is_content(&entry) {
            budget.deadline = budget.full_deadline;
        }
        retained.id = elements.len() as u32 + 1;
        retained.depth = depth.retained;
        child_depth.retained += 1;
        nearest = Some(retained.id);
        elements.push(retained);
        entries.push(entry);
    }
    if depth.ax >= 30 {
        budget.incomplete(TruncationReason::Depth, nearest);
        return Ok(());
    }
    if budget.expired() {
        budget.incomplete(TruncationReason::Time, nearest);
        return Ok(());
    }
    let children = match element.children_until(budget.deadline) {
        Err(failure) if depth.ax > 0 && failure.kind == crate::protocol::ErrorKind::Stale => {
            budget.incomplete(TruncationReason::Unreadable, nearest);
            return Ok(());
        }
        result => result?,
    };
    for child in children {
        if budget.expired() {
            break;
        }
        walk_until(
            child,
            child_depth,
            geometry,
            budget,
            elements,
            entries,
            nearest,
        )?;
    }
    if budget.expired() {
        budget.incomplete(TruncationReason::Time, nearest);
    }
    Ok(())
}

fn poll<E>(
    deadline: Instant,
    mut traversal: impl FnMut(
        Instant,
        &mut Vec<Element>,
        &mut Vec<E>,
    ) -> Result<WalkDetails, DriverError>,
    ready: impl Fn(&[E]) -> bool,
) -> Result<(Vec<Element>, Vec<E>, WalkDetails), DriverError> {
    let mut elements = vec![];
    let mut entries = vec![];
    let mut details = WalkDetails::default();
    loop {
        // In particular, don't start a retry after the final capped sleep.
        if Instant::now() >= deadline {
            return Ok((elements, entries, details));
        }
        // Each retry is a fresh snapshot, not an append to the frame controls
        // from the previous traversal. Keep the last nonempty snapshot if the
        // budget expires before a retry can retain any elements.
        let mut next_elements = vec![];
        let mut next_entries = vec![];
        let next_details = traversal(deadline, &mut next_elements, &mut next_entries)?;
        let is_ready = ready(&next_entries);
        if elements.is_empty() || !next_elements.is_empty() {
            elements = next_elements;
            entries = next_entries;
            details = next_details;
        }
        if is_ready || Instant::now() >= deadline {
            return Ok((elements, entries, details));
        }
        thread::sleep(
            Duration::from_millis(250).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

fn has_element_tree(entries: &[TableEntry]) -> bool {
    entries.iter().any(AxElement::is_content)
}

pub(super) struct CollectedTree {
    pub elements: Vec<Element>,
    pub entries: Vec<TableEntry>,
    pub omitted: u32,
    pub no_element_tree: bool,
    pub truncated: bool,
    pub truncated_reason: Option<TruncationReason>,
    pub truncated_subtrees: Vec<u32>,
}

pub(super) fn collect(
    window: &AxElement,
    geometry: CaptureGeometry,
    query: Option<&str>,
    max_elements: u32,
) -> Result<CollectedTree, DriverError> {
    let deadline = Instant::now() + EMPTY_TREE_RETRY_BUDGET;
    let (elements, entries, details) = poll(
        deadline,
        |deadline, elements, entries| {
            walk(
                window.clone(),
                Depth::default(),
                geometry,
                deadline,
                elements,
                entries,
            )
        },
        has_element_tree,
    )?;
    Ok(select_tree(elements, entries, details, query, max_elements))
}

fn select_tree(
    mut elements: Vec<Element>,
    entries: Vec<TableEntry>,
    details: WalkDetails,
    query: Option<&str>,
    max_elements: u32,
) -> CollectedTree {
    let no_element_tree = !has_element_tree(&entries);
    if let Some(query) = query {
        elements = filter_elements(&elements, query);
    }
    let omitted = elements
        .len()
        .saturating_sub(max_elements.min(1000) as usize) as u32;
    elements.truncate(max_elements.min(1000) as usize);
    // Keep walk ids until the driver maps them to session ids. Filters
    // select output only, so all live entries still participate in identity.
    let truncated_subtrees = details
        .subtrees
        .into_iter()
        .filter(|id| elements.iter().any(|element| element.id == *id))
        .collect();
    CollectedTree {
        elements,
        entries,
        omitted,
        no_element_tree,
        truncated: details.truncated,
        truncated_reason: details.reason,
        truncated_subtrees,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roles_are_stable_unlocalized_words() {
        assert_eq!(role_words("AXPopUpButton"), "pop up button");
        assert_eq!(role_words("AXTextField"), "text field");
        assert_eq!(role_words("AXRadioButton"), "radio button");
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    fn button(id: u32, label: &str) -> Element {
        Element {
            id,
            depth: 0,
            role: "button".into(),
            label: Some(label.into()),
            value: None,
            secure: false,
            frame: [0; 4],
        }
    }

    fn filtered_tree(query: Option<&str>, limit: u32) -> CollectedTree {
        let elements = vec![button(1, "A"), button(2, "Wanted"), button(3, "Wanted 2")];
        let entries = elements
            .iter()
            .map(|item| TableEntry {
                element: AxElement::application(i32::MAX - item.id as i32).unwrap(),
                role: "AXButton".into(),
                label: item.label.clone(),
                secure: false,
                window_frame_control: false,
            })
            .collect();
        select_tree(
            elements,
            entries,
            WalkDetails {
                truncated: true,
                reason: Some(TruncationReason::Unreadable),
                subtrees: vec![2, 3],
            },
            query,
            limit,
        )
    }

    #[test]
    fn filtering_preserves_the_windows_identity_table() {
        for tree in [filtered_tree(Some("Wanted"), 3), filtered_tree(None, 1)] {
            assert_eq!(tree.entries.len(), 3);
            assert_eq!(tree.entries[0].label.as_deref(), Some("A"));
        }
    }

    #[test]
    fn filtered_markers_follow_the_selected_element() {
        let tree = filtered_tree(Some("Wanted"), 1);
        assert_eq!(tree.elements[0].label.as_deref(), Some("Wanted"));
        assert_eq!(tree.truncated_subtrees, [tree.elements[0].id]);
    }

    #[test]
    fn frame_buttons_are_retried_until_content_arrives_without_duplicates() {
        let mut calls = 0;
        let (elements, entries, _) = poll(
            Instant::now() + Duration::from_secs(1),
            |_, elements, entries| {
                calls += 1;
                elements.push(button(1, "Close"));
                entries.push(true);
                if calls == 2 {
                    elements.push(button(2, "Content"));
                    entries.push(false);
                }
                Ok(WalkDetails::default())
            },
            |entries| entries.iter().any(|frame: &bool| !frame),
        )
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(
            elements
                .iter()
                .map(|element| element.id)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(entries, [true, false]);
    }

    #[test]
    fn a_title_bar_only_window_keeps_its_buttons_after_the_budget() {
        let started = Instant::now();
        let budget = Duration::from_millis(50);
        let mut calls = 0;
        let (elements, entries, _) = poll(
            started + budget,
            |_, elements, entries| {
                calls += 1;
                elements.push(button(1, "Close"));
                entries.push(true);
                Ok(WalkDetails::default())
            },
            |entries| entries.iter().any(|frame: &bool| !frame),
        )
        .unwrap();
        assert!(started.elapsed() >= budget);
        assert_eq!(calls, 1, "no retry after the final capped sleep");
        assert_eq!(elements[0].label.as_deref(), Some("Close"));
        assert_eq!(entries, [true]);
    }

    #[test]
    fn a_content_button_returns_in_the_first_traversal() {
        let mut calls = 0;
        let (_, entries, _) = poll(
            Instant::now() + Duration::from_secs(3),
            |_, elements, entries| {
                calls += 1;
                elements.push(button(1, "Content"));
                entries.push(false);
                Ok(WalkDetails::default())
            },
            |entries| entries.iter().any(|frame: &bool| !frame),
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(entries, [false]);
    }

    #[test]
    fn discarded_empty_poll_cannot_change_truncation() {
        let mut first = true;
        let (_, entries, details) = poll(
            Instant::now() + Duration::from_secs(2),
            |_, elements, entries| {
                if !std::mem::replace(&mut first, false) {
                    return Ok(WalkDetails {
                        truncated: true,
                        reason: Some(TruncationReason::Time),
                        subtrees: vec![],
                    });
                }
                elements.push(button(1, "Close"));
                entries.push(1);
                Ok(WalkDetails {
                    truncated: true,
                    reason: Some(TruncationReason::Unreadable),
                    subtrees: vec![1],
                })
            },
            |entries| entries.is_empty(),
        )
        .unwrap();
        assert_eq!(entries, [1]);
        assert!(details.truncated);
        assert_eq!(details.reason, Some(TruncationReason::Unreadable));
        assert_eq!(details.subtrees, [1]);
    }

    #[test]
    fn an_empty_final_traversal_keeps_the_last_frame_snapshot() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut calls = 0;
        let (elements, entries, _) = poll(
            deadline,
            |_, elements, entries| {
                calls += 1;
                if calls == 1 {
                    elements.push(button(1, "Close"));
                    entries.push(true);
                } else {
                    thread::sleep(deadline.saturating_duration_since(Instant::now()));
                }
                Ok(WalkDetails::default())
            },
            |entries| entries.iter().any(|frame: &bool| !frame),
        )
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(elements[0].label.as_deref(), Some("Close"));
        assert_eq!(entries, [true]);
    }

    #[derive(Clone)]
    struct Node {
        label: Option<&'static str>,
        delay: Duration,
        children: Vec<Node>,
    }
    impl Node {
        fn group(children: Vec<Self>) -> Self {
            Self {
                label: None,
                delay: Duration::ZERO,
                children,
            }
        }
        fn control(label: &'static str) -> Self {
            Self {
                label: Some(label),
                delay: Duration::ZERO,
                children: vec![],
            }
        }
    }
    impl TreeNode for Node {
        type Entry = ();
        fn is_content(_: &()) -> bool {
            true
        }
        fn retained(
            &self,
            _geometry: CaptureGeometry,
            _deadline: Instant,
        ) -> Result<Option<(Element, ())>, DriverError> {
            thread::sleep(self.delay);
            Ok(self.label.map(|label| {
                (
                    Element {
                        id: 0,
                        depth: 0,
                        role: "control".into(),
                        label: Some(label.into()),
                        value: None,
                        secure: false,
                        frame: [0; 4],
                    },
                    (),
                )
            }))
        }
        fn children_until(&self, _deadline: Instant) -> Result<Vec<Self>, DriverError> {
            Ok(self.children.clone())
        }
    }
    fn geometry() -> CaptureGeometry {
        CaptureGeometry {
            window_origin: (0.0, 0.0),
            window_size: (100.0, 100.0),
            image_size: (100, 100),
        }
    }
    #[derive(Clone)]
    struct FaultNode {
        node: Node,
        kind: crate::protocol::ErrorKind,
        on_children: bool,
    }
    impl TreeNode for FaultNode {
        type Entry = ();
        fn is_content(_: &()) -> bool {
            true
        }
        fn retained(
            &self,
            geometry: CaptureGeometry,
            deadline: Instant,
        ) -> Result<Option<(Element, ())>, DriverError> {
            if self.node.label == Some("Bad") && !self.on_children {
                return Err(super::super::error(self.kind, "unavailable node"));
            }
            self.node.retained(geometry, deadline)
        }
        fn children_until(&self, deadline: Instant) -> Result<Vec<Self>, DriverError> {
            if self.node.label == Some("Bad") && self.on_children {
                return Err(super::super::error(self.kind, "unavailable children"));
            }
            Ok(self
                .node
                .children_until(deadline)?
                .into_iter()
                .map(|node| Self {
                    node,
                    kind: self.kind,
                    on_children: self.on_children,
                })
                .collect())
        }
    }

    #[test]
    fn a_stale_child_does_not_hide_good_siblings_but_root_and_timeout_errors_fail() {
        use crate::protocol::ErrorKind;
        for on_children in [false, true] {
            let tree = FaultNode {
                node: Node::group(vec![
                    Node::control("First"),
                    Node::control("Bad"),
                    Node::control("Last"),
                ]),
                kind: ErrorKind::Stale,
                on_children,
            };
            let mut elements = vec![];
            let details = walk(
                tree.clone(),
                Depth::default(),
                geometry(),
                Instant::now() + Duration::from_secs(1),
                &mut elements,
                &mut vec![],
            )
            .unwrap();
            assert!(details.truncated, "a skipped stale subtree is incomplete");
            assert!(elements.iter().any(|e| e.label.as_deref() == Some("First")));
            assert!(elements.iter().any(|e| e.label.as_deref() == Some("Last")));
            assert_eq!(
                walk(
                    FaultNode {
                        node: Node::control("Bad"),
                        ..tree.clone()
                    },
                    Depth::default(),
                    geometry(),
                    Instant::now() + Duration::from_secs(1),
                    &mut vec![],
                    &mut vec![]
                )
                .unwrap_err()
                .kind,
                ErrorKind::Stale
            );
            assert_eq!(
                walk(
                    FaultNode {
                        kind: ErrorKind::Failed,
                        ..tree
                    },
                    Depth::default(),
                    geometry(),
                    Instant::now() + Duration::from_secs(1),
                    &mut vec![],
                    &mut vec![]
                )
                .unwrap_err()
                .kind,
                ErrorKind::Failed,
                "timeouts must remain fatal"
            );
        }
    }

    #[test]
    fn depth_cutoff_marks_the_nearest_visible_node() {
        for retained in [true, false] {
            let mut child = Node::group(vec![Node::control("Too deep")]);
            if retained {
                child.label = Some("Cutoff");
            }
            let root = Node {
                children: vec![child],
                ..Node::control("Parent")
            };
            let details = walk(
                root,
                Depth {
                    ax: 29,
                    retained: 0,
                },
                geometry(),
                Instant::now() + Duration::from_secs(1),
                &mut vec![],
                &mut vec![],
            )
            .unwrap();
            assert_eq!(details.reason, Some(TruncationReason::Depth));
            assert_eq!(details.subtrees, [if retained { 2 } else { 1 }]);
        }
    }

    #[test]
    fn stale_descendant_marks_parent_across_skipped_groups() {
        let root = FaultNode {
            node: Node {
                children: vec![Node::group(vec![Node::control("Bad")])],
                ..Node::control("Parent")
            },
            kind: crate::protocol::ErrorKind::Stale,
            on_children: false,
        };
        let details = walk(
            root,
            Depth::default(),
            geometry(),
            Instant::now() + Duration::from_secs(1),
            &mut vec![],
            &mut vec![],
        )
        .unwrap();
        assert_eq!(details.reason, Some(TruncationReason::Unreadable));
        assert_eq!(details.subtrees, [1]);
    }

    #[test]
    fn a_depth_limited_tree_does_not_certify_unseen_descendants() {
        let mut tree = Node::control("Password");
        for _ in 0..31 {
            tree = Node::group(vec![tree]);
        }
        let mut elements = vec![];
        let details = walk(
            tree,
            Depth::default(),
            geometry(),
            Instant::now() + Duration::from_secs(1),
            &mut elements,
            &mut vec![],
        )
        .unwrap();
        assert!(elements.is_empty());
        assert!(details.truncated, "a skipped deep subtree is incomplete");
    }

    #[test]
    fn a_depth_limited_walk_records_the_depth_reason() {
        let mut tree = Node::control("Password");
        for _ in 0..31 {
            tree = Node::group(vec![tree]);
        }
        let mut elements = vec![];
        let details = walk(
            tree,
            Depth::default(),
            geometry(),
            Instant::now() + Duration::from_secs(1),
            &mut elements,
            &mut vec![],
        )
        .unwrap();
        assert!(details.truncated);
        assert_eq!(
            details.reason,
            Some(crate::protocol::TruncationReason::Depth)
        );
    }

    #[test]
    fn omitted_branches_do_not_invent_query_ancestors() {
        let tree = Node::group(vec![
            Node::group(vec![Node::control("Unrelated button")]),
            Node::group(vec![Node::group(vec![Node::control("Wanted field")])]),
        ]);
        let (elements, _, _) = poll(
            Instant::now() + Duration::from_secs(3),
            |deadline, elements, entries| {
                walk(
                    tree.clone(),
                    Depth::default(),
                    geometry(),
                    deadline,
                    elements,
                    entries,
                )
            },
            |entries| !entries.is_empty(),
        )
        .unwrap();
        let filtered = filter_elements(&elements, "Wanted");
        assert_eq!(
            filtered
                .iter()
                .map(|e| e.label.as_deref().unwrap())
                .collect::<Vec<_>>(),
            vec!["Wanted field"]
        );
        assert_eq!(
            elements.iter().map(|e| e.depth).collect::<Vec<_>>(),
            vec![0, 0]
        );
        // Positive control: a retained parent really is kept for its descendant.
        let parent = Node {
            label: Some("Retained parent"),
            delay: Duration::ZERO,
            children: vec![Node::group(vec![Node::control("Wanted child")])],
        };
        let (elements, _, _) = poll(
            Instant::now() + Duration::from_secs(3),
            |deadline, elements, entries| {
                walk(
                    parent.clone(),
                    Depth::default(),
                    geometry(),
                    deadline,
                    elements,
                    entries,
                )
            },
            |entries| !entries.is_empty(),
        )
        .unwrap();
        assert_eq!(filter_elements(&elements, "Wanted").len(), 2);
        assert_eq!(
            elements.iter().map(|e| e.depth).collect::<Vec<_>>(),
            vec![0, 1]
        );
    }
    #[test]
    fn slow_empty_traversal_stops_within_one_read_of_the_wait_budget() {
        let read_budget = Duration::from_secs(2);
        let tree = Node {
            label: None,
            delay: read_budget,
            children: vec![Node {
                label: None,
                delay: read_budget,
                children: vec![Node {
                    label: None,
                    delay: read_budget,
                    children: vec![],
                }],
            }],
        };
        let start = Instant::now();
        let budget = Duration::from_secs(3);
        let (elements, _, _) = poll(
            start + budget,
            |deadline, elements, entries| {
                walk(
                    tree.clone(),
                    Depth::default(),
                    geometry(),
                    deadline,
                    elements,
                    entries,
                )
            },
            |entries| !entries.is_empty(),
        )
        .unwrap();
        assert!(
            elements.is_empty(),
            "the empty-tree observation must stay empty"
        );
        assert!(
            start.elapsed() < budget + read_budget + Duration::from_millis(200),
            "elapsed {:?} exceeded wait plus one read",
            start.elapsed()
        );
    }
    #[test]
    fn no_retry_starts_after_the_final_sleep() {
        let deadline = Instant::now() + Duration::from_millis(50);
        let mut calls = 0;
        poll::<()>(
            deadline,
            |deadline, _, _| {
                assert!(Instant::now() < deadline, "retry began after the deadline");
                calls += 1;
                Ok(WalkDetails::default())
            },
            |entries| !entries.is_empty(),
        )
        .unwrap();
        assert_eq!(calls, 1);
    }

    #[test]
    fn full_walk_cutoff_is_reported_without_extending_the_deadline() {
        let tree = Node {
            label: Some("Content"),
            delay: Duration::ZERO,
            children: vec![
                Node {
                    delay: Duration::from_millis(30),
                    ..Node::control("Slow")
                },
                Node::control("Last"),
            ],
        };
        for (budget_ms, expected_cutoff, expected_count) in [(20, true, 2), (100, false, 3)] {
            let start = Instant::now();
            let mut budget = WalkBudget {
                deadline: start + Duration::from_millis(5),
                full_deadline: start + Duration::from_millis(budget_ms),
                truncated: false,
                reason: None,
                subtrees: vec![],
            };
            let mut elements = vec![];
            walk_until(
                tree.clone(),
                Depth::default(),
                geometry(),
                &mut budget,
                &mut elements,
                &mut vec![],
                None,
            )
            .unwrap();
            assert_eq!(budget.truncated, expected_cutoff);
            assert_eq!(elements.len(), expected_count);
        }
    }
    #[test]
    fn a_full_tree_walk_outlives_the_empty_tree_retry_budget() {
        let tree = Node {
            label: Some("Content parent"),
            delay: Duration::ZERO,
            children: vec![
                Node {
                    delay: Duration::from_secs(2),
                    ..Node::control("First")
                },
                Node {
                    delay: Duration::from_secs(2),
                    ..Node::control("Second")
                },
                Node::control("Last"),
            ],
        };
        let (elements, _, _) = poll(
            Instant::now() + Duration::from_secs(3),
            |deadline, elements, entries| {
                walk(
                    tree.clone(),
                    Depth::default(),
                    geometry(),
                    deadline,
                    elements,
                    entries,
                )
            },
            |entries| !entries.is_empty(),
        )
        .unwrap();
        assert_eq!(
            elements
                .iter()
                .map(|e| e.label.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["Content parent", "First", "Second", "Last"]
        );
    }
}

#[cfg(test)]
#[test]
fn title_bar_buttons_do_not_count_as_an_element_tree() {
    let application = AxElement::application(i32::MAX).unwrap();
    let mut entries = vec![TableEntry {
        element: application,
        role: "AXButton".into(),
        label: None,
        secure: false,
        window_frame_control: true,
    }];
    assert!(!has_element_tree(&entries));
    entries[0].window_frame_control = false;
    assert!(has_element_tree(&entries));
}

#[cfg(test)]
mod security_tests {
    use super::super::ax::SubroleRead;
    use super::*;

    #[derive(Clone)]
    struct SecurityNode {
        role: Result<Option<&'static str>, ()>,
        subrole: Result<Option<&'static str>, ()>,
        children: Result<Vec<Self>, ()>,
        frame_readable: bool,
        expire_on_children: bool,
    }

    impl SecurityNode {
        fn clean(children: Vec<Self>) -> Self {
            Self {
                role: Ok(Some("AXTextField")),
                subrole: Ok(None),
                children: Ok(children),
                frame_readable: true,
                expire_on_children: false,
            }
        }
    }

    impl TreeNode for SecurityNode {
        type Entry = ();
        fn is_content(_: &()) -> bool {
            true
        }
        fn retained(
            &self,
            _geometry: CaptureGeometry,
            _deadline: Instant,
        ) -> Result<Option<(Element, ())>, DriverError> {
            assert!(
                self.frame_readable,
                "the security scan must not read frames"
            );
            Ok(None)
        }
        fn children_until(&self, deadline: Instant) -> Result<Vec<Self>, DriverError> {
            self.security_children_until(deadline)
        }
    }

    impl SecurityTreeNode for SecurityNode {
        fn security_role_until(&self, _deadline: Instant) -> Result<Option<String>, DriverError> {
            self.role.map(|role| role.map(str::to_owned)).map_err(|()| {
                super::super::error(crate::protocol::ErrorKind::Failed, "role read failed")
            })
        }
        fn security_subrole_until(&self, _deadline: Instant) -> Result<SubroleRead, DriverError> {
            Ok(match self.subrole {
                Ok(Some(value)) => SubroleRead::Value(value.into()),
                Ok(None) => SubroleRead::Absent,
                Err(()) => SubroleRead::Failure,
            })
        }
        fn security_children_until(&self, deadline: Instant) -> Result<Vec<Self>, DriverError> {
            if self.expire_on_children {
                thread::sleep(
                    deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1),
                );
            }
            self.children.clone().map_err(|()| {
                super::super::error(crate::protocol::ErrorKind::Failed, "children read failed")
            })
        }
    }

    fn scan(node: SecurityNode) -> SecurityScan {
        scan_security_until(Some(node), Instant::now() + Duration::from_secs(1), 4096)
    }

    #[test]
    fn a_clean_tree_is_safe_without_frame_reads() {
        assert_eq!(
            scan(SecurityNode::clean(vec![SecurityNode::clean(vec![])])),
            SecurityScan::Clean
        );
    }

    #[test]
    fn a_secure_node_with_an_unreadable_frame_is_still_secure() {
        let mut node = SecurityNode::clean(vec![]);
        node.subrole = Ok(Some("AXSecureTextField"));
        node.frame_readable = false;
        assert_eq!(
            scan(SecurityNode::clean(vec![node])),
            SecurityScan::SecurePresent
        );
    }

    #[test]
    fn a_failed_children_read_is_incomplete() {
        let mut node = SecurityNode::clean(vec![]);
        node.children = Err(());
        assert_eq!(scan(node), SecurityScan::Incomplete);
    }

    #[test]
    fn a_failed_role_read_is_incomplete() {
        let mut node = SecurityNode::clean(vec![]);
        node.role = Err(());
        assert_eq!(scan(node), SecurityScan::Incomplete);
    }

    #[test]
    fn a_failed_text_subrole_read_is_secure() {
        let mut node = SecurityNode::clean(vec![]);
        node.subrole = Err(());
        assert_eq!(scan(node), SecurityScan::SecurePresent);
    }

    #[test]
    fn a_failed_nontext_subrole_read_is_incomplete() {
        let mut node = SecurityNode::clean(vec![]);
        node.role = Ok(Some("AXButton"));
        node.subrole = Err(());
        assert_eq!(scan(node), SecurityScan::Incomplete);
    }

    #[test]
    fn an_unsupported_subrole_is_fine() {
        assert_eq!(scan(SecurityNode::clean(vec![])), SecurityScan::Clean);
    }

    #[test]
    fn a_missing_role_fails_closed() {
        let mut node = SecurityNode::clean(vec![]);
        node.role = Ok(None);
        assert_eq!(scan(node), SecurityScan::SecurePresent);
    }

    #[test]
    fn a_security_depth_cutoff_is_incomplete() {
        let mut node = SecurityNode::clean(vec![]);
        for _ in 0..30 {
            node = SecurityNode::clean(vec![node]);
        }
        assert_eq!(scan(node), SecurityScan::Incomplete);
    }

    #[test]
    fn a_security_element_count_cutoff_is_incomplete() {
        let node = SecurityNode::clean(vec![SecurityNode::clean(vec![])]);
        assert_eq!(
            scan_security_until(
                Some(node.clone()),
                Instant::now() + Duration::from_secs(1),
                2
            ),
            SecurityScan::Incomplete
        );
        assert_eq!(
            scan_security_until(Some(node), Instant::now() + Duration::from_secs(1), 3),
            SecurityScan::Clean
        );
    }

    #[test]
    fn an_expired_security_budget_is_incomplete() {
        assert_eq!(
            scan_security_until(Some(SecurityNode::clean(vec![])), Instant::now(), 4096),
            SecurityScan::Incomplete
        );
    }

    #[test]
    fn a_budget_expiring_during_the_final_children_read_is_incomplete() {
        let mut node = SecurityNode::clean(vec![]);
        node.expire_on_children = true;
        assert_eq!(
            scan_security_until(Some(node), Instant::now() + Duration::from_millis(50), 4096),
            SecurityScan::Incomplete,
        );
    }

    #[test]
    fn an_unavailable_window_is_incomplete() {
        assert_eq!(
            scan_security_until::<SecurityNode>(
                None,
                Instant::now() + Duration::from_secs(1),
                4096
            ),
            SecurityScan::Incomplete
        );
    }
}
