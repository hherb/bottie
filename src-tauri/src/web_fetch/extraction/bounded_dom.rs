//! HTML parsing with a ceiling on the number of nodes one page may create.
//!
//! The HTML parsing rules let a small page ask for a huge tree. Formatting elements such as
//! `<b>` that are still open when a paragraph ends are opened again in the next paragraph. A
//! page with 3,000 unclosed `<b>` elements, each with its own attribute so that the parser's
//! limit of three equal elements does not apply, and 6,000 paragraphs fits in 48 KiB and asks
//! for 18 million nodes. `dom_query` builds whatever the parser asks for, so [`BoundedSink`]
//! stands between the two and counts, and [`parse_html`] stops the parser when the count
//! passes the budget.

use std::borrow::Cow;
use std::cell::Cell;

use dom_query::{Document, NodeId};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeBuilderOpts, TreeSink};
use html5ever::{Attribute, ParseOpts, QualName, parse_document};

/// Parses `source` as an HTML document, or returns `None` when it asks for more than
/// `max_nodes` nodes. An attribute counts as a node.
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
        nodes: Cell::new(0),
        max_nodes,
    };
    let mut parser = parse_document(sink, options);
    // A piece ends at most one tag, and one tag asks for at most a few nodes for each element
    // that is open at that point. The tree therefore passes the budget by no more than a few
    // times the number of tags in the source before the parser is stopped.
    for piece in source.split_inclusive('>') {
        parser.process(StrTendril::from_slice(piece));
        if parser.tokenizer.sink.sink.is_over_budget() {
            return None;
        }
    }
    parser.finish()
}

/// Passes the parser's requests on to a [`Document`] and counts the nodes they ask for.
///
/// The sink cannot stop the parser, and it must answer every request with a real node: the
/// parser finds its place by the names and identities of the elements it created, and panics
/// when they are not what it asked for. [`parse_html`] therefore stops between two pieces of
/// the source, and [`TreeSink::finish`] returns `None` when the last piece passed the budget.
struct BoundedSink {
    /// The tree under construction.
    document: Document,
    /// Nodes the parser has asked for so far.
    nodes: Cell<usize>,
    /// Most nodes the page may ask for.
    max_nodes: usize,
}

impl BoundedSink {
    /// Counts `nodes` nodes that the parser asked for.
    ///
    /// Not counted: the doctype, and the content fragment that the document adds to each
    /// `<template>`. That is at most one more node for each counted one.
    fn count(&self, nodes: usize) {
        self.nodes.set(self.nodes.get().saturating_add(nodes));
    }

    /// Counts `child` when it is new text. An element was counted when it was created. Text
    /// also counts when the document merges it into the text node before it.
    fn count_text(&self, child: &NodeOrText<NodeId>) {
        if matches!(child, NodeOrText::AppendText(_)) {
            self.count(1);
        }
    }

    /// Whether the page has asked for more nodes than it may.
    fn is_over_budget(&self) -> bool {
        self.nodes.get() > self.max_nodes
    }
}

impl TreeSink for BoundedSink {
    type Handle = NodeId;
    type Output = Option<Document>;
    type ElemName<'a> = <Document as TreeSink>::ElemName<'a>;

    fn finish(self) -> Self::Output {
        (!self.is_over_budget()).then(|| self.document.finish())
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
        // The parser copies the attributes of a formatting element each time it opens the
        // element again, so they multiply as the elements do.
        self.count(1 + attributes.len());
        self.document.create_element(name, attributes, flags)
    }

    fn create_comment(&self, text: StrTendril) -> NodeId {
        self.count(1);
        self.document.create_comment(text)
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> NodeId {
        self.count(1);
        self.document.create_pi(target, data)
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        self.count_text(&child);
        self.document.append(parent, child);
    }

    fn append_before_sibling(&self, sibling: &NodeId, child: NodeOrText<NodeId>) {
        self.count_text(&child);
        self.document.append_before_sibling(sibling, child);
    }

    fn append_based_on_parent_node(
        &self,
        element: &NodeId,
        previous_element: &NodeId,
        child: NodeOrText<NodeId>,
    ) {
        self.count_text(&child);
        self.document
            .append_based_on_parent_node(element, previous_element, child);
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

#[cfg(test)]
mod tests {
    use super::parse_html;

    #[test]
    fn the_budget_counts_every_element_comment_and_run_of_text() {
        // `html`, `head`, `body`, `p`, the text and the comment.
        let source = "<p>a</p><!--c-->";
        assert!(parse_html(source, 6).is_some());
        assert!(parse_html(source, 5).is_none());
    }

    #[test]
    fn the_budget_counts_the_attributes_of_an_element() {
        // The parser copies the attributes of a formatting element each time it opens it again.
        let source = "<p a b c>";
        assert!(parse_html(source, 7).is_some());
        assert!(parse_html(source, 6).is_none());
    }

    #[test]
    fn markup_after_the_budget_is_spent_is_refused_without_a_panic() {
        // The budget runs out inside the first table cell. When the sink then handed out a
        // stand-in for every further node, the first tail made the parser panic: it looks for
        // the elements it created by name. The parser now stops before it reads a tail.
        let spent = format!("<table><tr><td><p><b 0><b 1>{}", "<p>x".repeat(50));
        for tail in [
            "</td><td>y</tr><td>z",
            "</b></p></td></tr></table><b>z</b>",
            "<template>x</template>",
            "<table>text<tr><td>z",
            "<form><select><option>z</select></form>",
        ] {
            assert!(
                parse_html(&format!("{spent}{tail}"), 20).is_none(),
                "{tail}"
            );
        }
    }
}
