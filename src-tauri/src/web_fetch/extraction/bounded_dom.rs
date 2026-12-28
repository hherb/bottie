//! HTML parsing with a ceiling on the number of nodes one page may create.
//!
//! The HTML parsing rules let a small page ask for a huge tree. Formatting elements such as
//! `<b>` that are still open when a paragraph ends are opened again in the next paragraph. A
//! page with 3,000 unclosed `<b>` elements and 6,000 paragraphs fits in 48 KiB and asks for
//! 18 million nodes. `dom_query` builds whatever the parser asks for, so [`BoundedSink`]
//! stands between the two and counts.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell};

use dom_query::{Document, NodeId};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeBuilderOpts, TreeSink};
use html5ever::{Attribute, ParseOpts, QualName, parse_document};

/// Parses `source` as an HTML document, or returns `None` when it asks for more than
/// `max_nodes` nodes.
///
/// The parser treats `<noscript>` as a browser with scripting does: its content is plain
/// text up to `</noscript>`. Without that, markup left open inside `<noscript>` takes the
/// rest of the page with it.
pub(super) fn parse_html(source: &str, max_nodes: usize) -> Option<Document> {
    let options = ParseOpts {
        tree_builder: TreeBuilderOpts {
            scripting_enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let sink = BoundedSink {
        document: Document::default(),
        nodes_left: Cell::new(Some(max_nodes)),
        spare: OnceCell::new(),
    };
    parse_document(sink, options).one(source)
}

/// Passes the parser's requests on to a [`Document`] until the node budget is spent.
///
/// The parser cannot be stopped from inside, so after that the sink adds nothing more: every
/// new node is the same detached spare element, and nothing is appended. The parser then
/// runs to the end of the source without growing the tree, and [`TreeSink::finish`] returns
/// `None`.
struct BoundedSink {
    /// The tree under construction.
    document: Document,
    /// Nodes that may still be created; `None` once the page asked for more than its budget.
    nodes_left: Cell<Option<usize>>,
    /// The element handed out in place of every node that is over budget.
    spare: OnceCell<NodeId>,
}

impl BoundedSink {
    /// Takes one node from the budget; `false` when none is left.
    ///
    /// Text also counts when the document merges it into the text node before it, so the
    /// count can be higher than the number of nodes, never lower.
    fn take_node(&self) -> bool {
        let left = self.nodes_left.get().and_then(|left| left.checked_sub(1));
        self.nodes_left.set(left);
        left.is_some()
    }

    /// Whether `child` may be put into the tree: never once the budget is spent, and new
    /// text only while a node is left.
    fn admits(&self, child: &NodeOrText<NodeId>) -> bool {
        self.nodes_left.get().is_some()
            && (matches!(child, NodeOrText::AppendNode(_)) || self.take_node())
    }

    /// The detached element that stands in for a node that is over budget.
    fn spare(&self) -> NodeId {
        *self
            .spare
            .get_or_init(|| self.document.tree.new_element("span").id)
    }
}

impl TreeSink for BoundedSink {
    type Handle = NodeId;
    type Output = Option<Document>;
    type ElemName<'a> = <Document as TreeSink>::ElemName<'a>;

    fn finish(self) -> Self::Output {
        self.nodes_left.get().map(|_| self.document.finish())
    }

    /// Parse errors are not kept: nothing reads them, and a page could add one per byte.
    fn parse_error(&self, _message: Cow<'static, str>) {}

    fn get_document(&self) -> NodeId {
        self.document.get_document()
    }

    fn elem_name<'a>(&'a self, target: &'a NodeId) -> Self::ElemName<'a> {
        self.document.elem_name(target)
    }

    fn create_element(
        &self,
        name: QualName,
        attributes: Vec<Attribute>,
        flags: ElementFlags,
    ) -> NodeId {
        if self.take_node() {
            self.document.create_element(name, attributes, flags)
        } else {
            self.spare()
        }
    }

    fn create_comment(&self, text: StrTendril) -> NodeId {
        if self.take_node() {
            self.document.create_comment(text)
        } else {
            self.spare()
        }
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> NodeId {
        if self.take_node() {
            self.document.create_pi(target, data)
        } else {
            self.spare()
        }
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        if self.admits(&child) {
            self.document.append(parent, child);
        }
    }

    fn append_before_sibling(&self, sibling: &NodeId, child: NodeOrText<NodeId>) {
        if self.admits(&child) {
            self.document.append_before_sibling(sibling, child);
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &NodeId,
        previous_element: &NodeId,
        child: NodeOrText<NodeId>,
    ) {
        if self.admits(&child) {
            self.document
                .append_based_on_parent_node(element, previous_element, child);
        }
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        self.document
            .append_doctype_to_document(name, public_id, system_id);
    }

    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        self.document.get_template_contents(target)
    }

    fn same_node(&self, first: &NodeId, second: &NodeId) -> bool {
        self.document.same_node(first, second)
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.document.set_quirks_mode(mode);
    }

    fn add_attrs_if_missing(&self, target: &NodeId, attributes: Vec<Attribute>) {
        self.document.add_attrs_if_missing(target, attributes);
    }

    fn remove_from_parent(&self, target: &NodeId) {
        self.document.remove_from_parent(target);
    }

    fn reparent_children(&self, node: &NodeId, new_parent: &NodeId) {
        self.document.reparent_children(node, new_parent);
    }

    fn is_mathml_annotation_xml_integration_point(&self, handle: &NodeId) -> bool {
        self.document
            .is_mathml_annotation_xml_integration_point(handle)
    }
}
