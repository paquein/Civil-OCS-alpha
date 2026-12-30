// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading the two XML parts of a `.pkt`: the `.xaml` workflow and the
//! `.atc` tool definition.
//!
//! Only data is read. Nothing is resolved through the XML (no DTD, no
//! external references, no code), and the compiled `.dll` in the same ZIP is
//! never read (composer plan, PKT import).
//!
//! A Civil 3D workflow is a Windows Workflow Foundation `Flowchart`: steps
//! chained through `FlowStep.Next`, with `FlowDecision` nodes whose
//! condition and both branches' steps are kept. Each step is one activity
//! from the Subassembly Composer activity library (`CreatePoint`,
//! `CreateLink`, `CreateShape`, `CreateCurve`, `CreateAuxPoint`,
//! `LinkIntersection`).
//!
//! The `.atc` holds the tool's parameter defaults (`<Params>`), which the
//! XAML itself does not carry.

use std::collections::HashMap;

use roxmltree::{Document, NodeId};

use crate::Result;

/// The XAML namespace, where `x:Members` and `x:Property` live.
const XAML_NS: &str = "http://schemas.microsoft.com/winfx/2006/xaml";

/// One `<x:Property>` of the workflow's members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Member {
    pub name: String,
    /// The XAML type, such as `InArgument(x:Double)`.
    pub ty: String,
}

/// One activity step, with the attributes and arguments the importer reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Activity {
    pub kind: Kind,
    /// `PointNumber`, `LinkNumber` or `ShapeNumber`; empty when absent.
    pub name: String,
    /// The step's label in the workflow (`DisplayName`).
    pub display: String,
    /// Un-namespaced attributes and namespaced ones by their local name.
    pub attrs: HashMap<String, String>,
    /// The child property elements the importer reads.
    pub args: Vec<Arg>,
    pub lists: HashMap<String, Vec<String>>,
}

/// An activity argument: `<InArgument x:TypeArguments="x:Double"
/// x:Key="DeltaX1">0</InArgument>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Arg {
    pub key: String,
    /// The declared type (`x:Double`, `asw:OffsetTarget`, ...); empty when
    /// the attribute is absent.
    pub ty: String,
    pub text: String,
}

/// The activity library's steps. An unknown step is kept, with its name, so
/// the report can list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    CreatePoint,
    CreateAuxPoint,
    CreateLink,
    CreateShape,
    CreateCurve,
    LinkIntersection,
    Other(String),
}

impl Kind {
    fn of(local: &str) -> Option<Self> {
        Some(match local {
            "CreatePoint" => Self::CreatePoint,
            "CreateAuxPoint" => Self::CreateAuxPoint,
            "CreateLink" => Self::CreateLink,
            "CreateShape" => Self::CreateShape,
            "CreateCurve" => Self::CreateCurve,
            "LinkIntersection" => Self::LinkIntersection,
            _ if !local.contains('.') => Self::Other(local.to_owned()),
            _ => return None,
        })
    }

    /// The step's name in messages.
    pub fn label(&self) -> &str {
        match self {
            Self::CreatePoint => "CreatePoint",
            Self::CreateAuxPoint => "CreateAuxPoint",
            Self::CreateLink => "CreateLink",
            Self::CreateShape => "CreateShape",
            Self::CreateCurve => "CreateCurve",
            Self::LinkIntersection => "LinkIntersection",
            Self::Other(name) => name,
        }
    }
}

/// One `FlowDecision`: its condition and the activities in each branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decision {
    /// The condition as written, between its brackets.
    pub condition: String,
    /// The `FlowDecision.True` steps: indices into [`Workflow::activities`].
    /// A nested decision's steps belong to that decision, not to this one.
    pub yes: Vec<usize>,
    /// The `FlowDecision.False` steps, likewise.
    pub no: Vec<usize>,
    /// How many activities come before the decision in document order: the
    /// points its condition may read are those bound by then.
    pub at: usize,
    /// Whether the flow to the decision could be followed (it is not on or
    /// after a loop or a switch): only then do [`Workflow::guards`] name it.
    pub followed: bool,
}

/// When a step runs, as the decisions that lead to it: alternatives (any
/// one is enough), each a list of decisions that must all have gone one
/// way (`true`: the decision's `True` branch). `[[]]` is "always".
pub(crate) type Guard = Vec<Vec<(usize, bool)>>;

/// The guard of a step every run reaches.
pub(crate) fn always() -> Guard {
    vec![Vec::new()]
}

/// The parsed `.xaml` workflow.
#[derive(Debug, Clone)]
pub(crate) struct Workflow {
    /// `Right`, `Left` or `None`, from the root's `this:Subassembly.Side`.
    pub side: Option<String>,
    pub members: Vec<Member>,
    pub activities: Vec<Activity>,
    /// The `FlowDecision` nodes, in document order.
    pub decisions: Vec<Decision>,
    /// Each activity's [`Guard`], found by following the flowchart from its
    /// start through every nested step, decision branch and `x:Reference`
    /// jump. `None` where the flow could not be followed (a loop, a
    /// switch, a step nothing leads to).
    pub guards: Vec<Option<Guard>>,
}

/// Read the workflow. The text must already be decoded UTF-8; a leading BOM
/// is dropped.
pub(crate) fn parse_workflow(text: &str) -> Result<Workflow> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let doc = Document::parse(text).map_err(|e| crate::Error(format!("the workflow XML is not well formed: {e}")))?;
    let root = doc.root_element();
    let side = root
        .attributes()
        .find(|a| a.name() == "Subassembly.Side")
        .and_then(|a| a.value().split('"').nth(1))
        .map(str::to_owned);
    let mut members = Vec::new();
    for node in doc.descendants().filter(|n| n.is_element()) {
        if node.tag_name().name() == "Property" && node.tag_name().namespace() == Some(XAML_NS) {
            if let (Some(name), Some(ty)) = (attr(&node, "Name"), attr(&node, "Type")) {
                members.push(Member { name, ty });
            }
        }
    }
    let mut activities = Vec::new();
    let mut activity_at = HashMap::new();
    let mut decision_nodes = Vec::new();
    for node in doc.descendants().filter(|n| n.is_element()) {
        if node.tag_name().name() == "FlowDecision" {
            if attr(&node, "Condition").is_some() {
                decision_nodes.push((node, activities.len()));
            }
            continue;
        }
        if !node.tag_name().namespace().is_some_and(|n| n.contains("ActivityLibrary")) {
            continue;
        }
        let Some(kind) = Kind::of(node.tag_name().name()) else { continue };
        activity_at.insert(node.id(), activities.len());
        activities.push(activity(&node, kind));
    }
    let mut decisions: Vec<Decision> = decision_nodes
        .iter()
        .map(|(node, at)| Decision {
            condition: attr(node, "Condition").unwrap_or_default(),
            yes: branch_steps(node, "FlowDecision.True", &activity_at),
            no: branch_steps(node, "FlowDecision.False", &activity_at),
            at: *at,
            followed: false,
        })
        .collect();
    let decision_ids: Vec<NodeId> = decision_nodes.iter().map(|(node, _)| node.id()).collect();
    let guards = flow_guards(&doc, &decision_ids, &activity_at, activities.len(), &mut decisions);
    Ok(Workflow { side, members, activities, decisions, guards })
}

/// The most alternatives a [`Guard`] may hold before the flow counts as
/// not followed: real workflows have a handful.
const MAX_ALTERNATIVES: usize = 64;

fn is_flow_node(node: &roxmltree::Node<'_, '_>) -> bool {
    node.is_element() && matches!(node.tag_name().name(), "FlowStep" | "FlowDecision" | "FlowSwitch")
}

/// The flow node `node` sits in, and the decision branch between them
/// (`Some(true)` under `FlowDecision.True`, `Some(false)` under `.False`).
fn flow_parent<'a, 'i>(node: &roxmltree::Node<'a, 'i>) -> Option<(roxmltree::Node<'a, 'i>, Option<bool>)> {
    let mut branch = None;
    for up in node.ancestors().skip(1) {
        if is_flow_node(&up) {
            return Some((up, branch));
        }
        if up.is_element() {
            match up.tag_name().name() {
                "FlowDecision.True" => branch = Some(true),
                "FlowDecision.False" => branch = Some(false),
                _ => {}
            }
        }
    }
    None
}

/// `{x:Reference NAME}` → `NAME`.
fn reference_name(value: &str) -> Option<&str> {
    let inner = value.trim().strip_prefix('{')?.strip_suffix('}')?.trim();
    let rest = inner.strip_prefix("x:Reference")?;
    let name = rest.trim();
    (!name.is_empty() && rest.starts_with(char::is_whitespace)).then_some(name)
}

/// `guard` with contradictions and repeats removed and the plain
/// absorptions done: `A or (A and B)` is `A`, `(A and B) or (A and not B)`
/// is `A`, `A or (not A and B)` is `A or B`.
pub(crate) fn simplify(mut guard: Guard) -> Guard {
    for alt in &mut guard {
        alt.sort();
        alt.dedup();
    }
    guard.retain(|alt| !alt.iter().any(|(d, way)| alt.contains(&(*d, !way))));
    loop {
        guard.sort();
        guard.dedup();
        let mut changed = false;
        // An alternative that another one is a part of adds nothing.
        let snapshot = guard.clone();
        guard.retain(|alt| !snapshot.iter().any(|other| other.len() < alt.len() && other.iter().all(|l| alt.contains(l))));
        changed |= guard.len() != snapshot.len();
        // `X or (not l and Y)`, with the rest of X all in Y: Y needs no `not l`.
        'scan: for y in 0..guard.len() {
            for x in 0..guard.len() {
                if x == y {
                    continue;
                }
                let drop = guard[y].iter().position(|(d, way)| {
                    guard[x].contains(&(*d, !way)) && guard[x].iter().all(|l| *l == (*d, !way) || guard[y].contains(l))
                });
                if let Some(at) = drop {
                    guard[y].remove(at);
                    changed = true;
                    break 'scan;
                }
            }
        }
        if !changed {
            return guard;
        }
    }
}

/// Follow the flowchart and give each activity its [`Guard`]; mark the
/// decisions the flow could be followed to.
fn flow_guards(
    doc: &Document<'_>,
    decision_ids: &[NodeId],
    activity_at: &HashMap<NodeId, usize>,
    activities: usize,
    decisions: &mut [Decision],
) -> Vec<Option<Guard>> {
    let nodes: Vec<roxmltree::Node<'_, '_>> = doc.descendants().filter(is_flow_node).collect();
    let index: HashMap<NodeId, usize> = nodes.iter().enumerate().map(|(i, n)| (n.id(), i)).collect();
    let named: HashMap<String, usize> = nodes.iter().enumerate().filter_map(|(i, n)| attr(n, "Name").map(|name| (name, i))).collect();
    let decision_of = |i: usize| decision_ids.iter().position(|id| *id == nodes[i].id());
    // An edge: from, to, and the decision's way it is taken on. A decision
    // with no readable condition guards nothing: both its ways are "always".
    let mut edges: Vec<(usize, usize, Option<(usize, bool)>)> = Vec::new();
    let mut edge = |from: usize, to: usize, branch: Option<bool>| {
        let literal = branch.and_then(|way| decision_of(from).map(|d| (d, way)));
        edges.push((from, to, literal));
    };
    let mut starts: Vec<usize> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        if let Some((parent, branch)) = flow_parent(node) {
            edge(index[&parent.id()], i, branch);
        }
        for (key, branch) in [("Next", None), ("True", Some(true)), ("False", Some(false))] {
            if let Some(to) = node.attribute(key).and_then(reference_name).and_then(|name| named.get(name)) {
                edge(i, *to, branch);
            }
        }
    }
    for node in doc.descendants().filter(|n| n.is_element()) {
        if node.tag_name().name() == "Reference" && node.tag_name().namespace() == Some(XAML_NS) {
            let Some(to) = named.get(&text_of(&node)) else { continue };
            // The flowchart's own list of its nodes has no flow parent.
            if let Some((parent, branch)) = flow_parent(&node) {
                edge(index[&parent.id()], *to, branch);
            }
        }
        if node.tag_name().name() == "Flowchart" {
            if let Some(to) = node.attribute("StartNode").and_then(reference_name).and_then(|name| named.get(name)) {
                starts.push(*to);
            }
        }
    }
    for (i, node) in nodes.iter().enumerate() {
        if flow_parent(node).is_none() && !edges.iter().any(|(_, to, _)| *to == i) {
            starts.push(i);
        }
    }
    // In dependency order: a node is worked out once every edge into it
    // is. What a loop holds, and all after it, is never reached.
    let mut waiting: Vec<usize> = (0..nodes.len()).map(|i| edges.iter().filter(|(_, to, _)| *to == i).count()).collect();
    let mut guard: Vec<Option<Guard>> = vec![None; nodes.len()];
    let mut partial: Vec<Guard> = vec![Vec::new(); nodes.len()];
    let mut ready: Vec<usize> = Vec::new();
    for &start in &starts {
        partial[start] = always();
        if waiting[start] == 0 && !ready.contains(&start) {
            ready.push(start);
        }
    }
    while let Some(i) = ready.pop() {
        let mine = simplify(std::mem::take(&mut partial[i]));
        let usable = !mine.is_empty() && mine.len() <= MAX_ALTERNATIVES && nodes[i].tag_name().name() != "FlowSwitch";
        for (_, to, literal) in edges.iter().filter(|(from, _, _)| *from == i) {
            if waiting[*to] == usize::MAX {
                continue;
            }
            if !usable {
                // Not followed here, so not after it either.
                waiting[*to] = usize::MAX;
                continue;
            }
            for alt in &mine {
                let mut alt = alt.clone();
                alt.extend(*literal);
                partial[*to].push(alt);
            }
            waiting[*to] -= 1;
            if waiting[*to] == 0 {
                ready.push(*to);
            }
        }
        if usable {
            guard[i] = Some(mine);
        }
    }
    for (i, slot) in guard.iter().enumerate() {
        if let (Some(_), Some(d)) = (slot, decision_of(i)) {
            decisions[d].followed = true;
        }
    }
    let mut out = vec![None; activities];
    for node in doc.descendants().filter(|n| n.is_element()) {
        let Some(&activity) = activity_at.get(&node.id()) else { continue };
        out[activity] = match flow_parent(&node) {
            Some((parent, branch)) => {
                let from = index[&parent.id()];
                // A step written straight into a branch, with no FlowStep.
                let literal = branch.and_then(|way| decision_of(from).map(|d| (d, way)));
                guard[from].clone().map(|mut g| {
                    for alt in &mut g {
                        alt.extend(literal);
                    }
                    simplify(g)
                })
            }
            None => Some(always()),
        };
    }
    out
}

/// The branch's own activities: the chain of `FlowStep`s, stopping at a
/// nested `FlowDecision`, whose steps belong to that decision.
fn branch_steps(node: &roxmltree::Node<'_, '_>, branch: &str, at: &HashMap<NodeId, usize>) -> Vec<usize> {
    let mut steps = Vec::new();
    for child in node.children().filter(|c| c.is_element()) {
        if child.tag_name().name() == branch {
            collect_steps(&child, at, &mut steps);
        }
    }
    steps
}

fn collect_steps(node: &roxmltree::Node<'_, '_>, at: &HashMap<NodeId, usize>, steps: &mut Vec<usize>) {
    for child in node.children().filter(|c| c.is_element()) {
        if child.tag_name().name() == "FlowDecision" {
            continue;
        }
        if let Some(&index) = at.get(&child.id()) {
            steps.push(index);
        }
        collect_steps(&child, at, steps);
    }
}

fn activity(node: &roxmltree::Node<'_, '_>, kind: Kind) -> Activity {
    let mut attrs = HashMap::new();
    for a in node.attributes() {
        let name = a.name();
        // Presentation hints are not content.
        if name.contains("HintSize") || name.starts_with("Virtualized") {
            continue;
        }
        attrs.insert(name.to_owned(), a.value().to_owned());
    }
    let name = attrs
        .get("PointNumber")
        .or_else(|| attrs.get("LinkNumber"))
        .or_else(|| attrs.get("ShapeNumber"))
        .cloned()
        .unwrap_or_default();
    let display = attrs.get("DisplayName").cloned().unwrap_or_default();
    let mut args = Vec::new();
    let mut lists = HashMap::new();
    for child in node.children().filter(|c| c.is_element()) {
        let local = child.tag_name().name();
        let Some((_, property)) = local.split_once('.') else { continue };
        if property == "Arguments" {
            for arg in child.children().filter(|c| c.is_element()) {
                let key = attr(&arg, "Key").unwrap_or_default();
                let ty = attr(&arg, "TypeArguments").unwrap_or_default();
                args.push(Arg { key, ty, text: text_of(&arg) });
            }
        } else {
            let mut items = Vec::new();
            for list in child.children().filter(|c| c.is_element()) {
                for item in list.children().filter(|c| c.is_element()) {
                    items.push(text_of(&item));
                }
            }
            if !items.is_empty() {
                lists.insert(property.to_owned(), items);
            }
        }
    }
    Activity { kind, name, display, attrs, args, lists }
}

/// An attribute by local name, namespaced or not.
fn attr(node: &roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    node.attributes().find(|a| a.name() == name).map(|a| a.value().to_owned())
}

/// An element's text, trimmed.
fn text_of(node: &roxmltree::Node<'_, '_>) -> String {
    node.text().unwrap_or_default().trim().to_owned()
}

/// One parameter of the `.atc` tool definition: its default, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AtcParam {
    pub value: String,
    /// `DataType` as written (`double`, `long`, `bool`, `string`).
    pub data_type: String,
    /// An enumeration's values, in order: (name as displayed, the number
    /// the value text picks it by), from `<Enum><Name DisplayName=…>n</Name>`.
    pub choices: Vec<(String, String)>,
}

/// The parsed `.atc` tool definition.
#[derive(Debug, Clone, Default)]
pub(crate) struct Atc {
    pub params: Vec<(String, AtcParam)>,
}

impl Atc {
    /// The parameter called `name`, ignoring case.
    pub fn param(&self, name: &str) -> Option<&AtcParam> {
        self.params.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, p)| p)
    }
}

/// Read the tool definition. It holds the parameter defaults the XAML lacks
/// (`<Params>` in the tool palette category).
pub(crate) fn parse_atc(text: &str) -> Result<Atc> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let doc = Document::parse(text).map_err(|e| crate::Error(format!("the .atc XML is not well formed: {e}")))?;
    let mut params = Vec::new();
    if let Some(params_node) = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "Params") {
        for p in params_node.children().filter(|c| c.is_element()) {
            let name = p.tag_name().name().to_owned();
            let choices = p
                .children()
                .filter(|c| c.is_element() && c.tag_name().name() == "Enum")
                .flat_map(|e| e.children().filter(|c| c.is_element()))
                .map(|c| {
                    let shown = c.attribute("DisplayName").filter(|d| !d.trim().is_empty()).unwrap_or(c.tag_name().name());
                    (shown.trim().to_owned(), text_of(&c))
                })
                .collect();
            let data_type = p.attribute("DataType").unwrap_or_default().trim().to_owned();
            params.push((name, AtcParam { value: text_of(&p), data_type, choices }));
        }
    }
    Ok(Atc { params })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTER: &str = r#"<?xml version="1.0"?>
<Category xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <Tools>
    <Tool Name="ACERA">
      <Data><AeccDbSubassembly><Params>
        <Side DataType="long" TypeInfo="16">0</Side>
        <X1 DataType="double" TypeInfo="16">1</X1>
        <Y1 DataType="double" TypeInfo="16">0.1</Y1>
      </Params></AeccDbSubassembly></Data>
    </Tool>
  </Tools>
</Category>"#;

    #[test]
    fn the_atc_gives_names_and_defaults() {
        let atc = parse_atc(OUTER).unwrap();
        assert_eq!(atc.param("x1").unwrap().value, "1");
        assert_eq!(atc.param("Y1").unwrap().value, "0.1");
        assert!(atc.param("nope").is_none());
    }

    #[test]
    fn a_workflow_with_members_steps_and_a_decision() {
        let text = r#"<Activity xmlns="http://schemas.microsoft.com/netfx/2009/xaml/activities"
 xmlns:asa1="clr-namespace:Autodesk.SubassemblyComposer.ActivityLibrary;assembly=Subassembly.ActivityLibrary"
 xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
 xmlns:this="clr-namespace:" xmlns:sap="http://schemas.microsoft.com/netfx/2009/xaml/activities/presentation"
 this:Subassembly.Side="[new EnumType(1, &quot;Left&quot;, &quot;Side&quot;)]">
 <x:Members>
  <x:Property Name="Geometry" Type="InOutArgument(asw:Geometry)" />
  <x:Property Name="X1" Type="InArgument(x:Double)" />
 </x:Members>
 <Flowchart>
  <Flowchart.StartNode>
   <FlowStep>
    <asa1:CreatePoint ActivityId="1" PointNumber="P1" DisplayName="P1" Positioning="DeltaXAndDeltaY" AutoLink="False">
      <asa1:CreatePoint.Arguments>
        <InArgument x:TypeArguments="x:Double" x:Key="DeltaX1">0</InArgument>
        <InArgument x:TypeArguments="x:Double" x:Key="DeltaY1">0</InArgument>
      </asa1:CreatePoint.Arguments>
    </asa1:CreatePoint>
    <FlowStep.Next>
     <FlowStep>
      <asa1:CreatePoint ActivityId="2" PointNumber="P2" DisplayName="P2&amp;L1" FromPoint="P1" Positioning="SlopeAndDeltaX" AutoLink="True" AutoLinkGeometryName="L1">
        <asa1:CreatePoint.Arguments>
          <InArgument x:TypeArguments="x:Double" x:Key="Slope2">[-PEND]</InArgument>
          <InArgument x:TypeArguments="x:Double" x:Key="DeltaX2">[X1]</InArgument>
        </asa1:CreatePoint.Arguments>
        <asa1:CreatePoint.PointCodes><scg:List xmlns:scg="clr-namespace:System.Collections.Generic;assembly=mscorlib"><InArgument x:TypeArguments="x:String">TOP</InArgument></scg:List></asa1:CreatePoint.PointCodes>
       <FlowStep.Next>
        <FlowDecision Condition="[P2.Y&gt;P1.Y]">
          <FlowDecision.True>
            <FlowStep>
              <asa1:CreateLink ActivityId="3" LinkNumber="L2" StartPoint="P2" EndPoint="P1" />
            </FlowStep>
          </FlowDecision.True>
          <FlowDecision.False>
            <FlowStep>
              <asa1:CreateShape ActivityId="4" ShapeNumber="S1" Links="L1" />
            </FlowStep>
          </FlowDecision.False>
        </FlowDecision>
       </FlowStep.Next>
      </asa1:CreatePoint>
     </FlowStep>
    </FlowStep.Next>
   </FlowStep>
  </Flowchart.StartNode>
 </Flowchart>
</Activity>"#;
        let w = parse_workflow(text).unwrap();
        assert_eq!(w.side.as_deref(), Some("Left"));
        assert_eq!(w.members.len(), 2);
        assert_eq!(w.members[1].name, "X1");
        assert_eq!(w.members[1].ty, "InArgument(x:Double)");
        assert_eq!(w.activities.len(), 4);
        let p2 = &w.activities[1];
        assert_eq!(p2.kind, Kind::CreatePoint);
        assert_eq!(p2.name, "P2");
        assert_eq!(p2.attrs.get("FromPoint").map(String::as_str), Some("P1"));
        assert_eq!(p2.attrs.get("AutoLink").map(String::as_str), Some("True"));
        assert_eq!(p2.args.len(), 2);
        assert!(p2.lists["PointCodes"] == vec!["TOP".to_owned()]);
        assert_eq!(w.decisions.len(), 1);
        assert_eq!(w.decisions[0].condition, "[P2.Y>P1.Y]");
        assert_eq!(w.decisions[0].yes, vec![2], "the link is the true branch");
        assert_eq!(w.decisions[0].no, vec![3], "the shape is the false branch");
        assert!(matches!(w.activities[2].kind, Kind::CreateLink));
        assert!(matches!(w.activities[3].kind, Kind::CreateShape));
    }

    #[test]
    fn guards_simplify_to_what_they_mean() {
        let (a, b) = (0usize, 1usize);
        assert_eq!(simplify(vec![vec![(a, true), (a, false)]]), Guard::new(), "a contradiction is never");
        assert_eq!(simplify(vec![vec![(a, true)], vec![(a, true), (b, true)]]), vec![vec![(a, true)]], "A or (A and B)");
        assert_eq!(simplify(vec![vec![(a, true), (b, true)], vec![(a, true), (b, false)]]), vec![vec![(a, true)]], "(A and B) or (A and not B)");
        assert_eq!(simplify(vec![vec![(a, true)], vec![(a, false), (b, true)]]), vec![vec![(a, true)], vec![(b, true)]], "A or (not A and B)");
        assert_eq!(simplify(vec![vec![(a, true)], vec![(a, false)]]), always(), "A or not A");
        assert_eq!(simplify(vec![vec![(b, false), (a, true)]]), vec![vec![(a, true), (b, false)]], "sorted, otherwise kept");
    }

    fn flow(body: &str) -> Workflow {
        parse_workflow(&format!(
            r#"<Activity xmlns="http://schemas.microsoft.com/netfx/2009/xaml/activities"
 xmlns:asa1="clr-namespace:Autodesk.SubassemblyComposer.ActivityLibrary;assembly=Subassembly.ActivityLibrary"
 xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
 <Flowchart><Flowchart.StartNode>{body}</Flowchart.StartNode></Flowchart></Activity>"#
        ))
        .unwrap()
    }

    fn guard_of<'a>(w: &'a Workflow, point: &str) -> &'a Option<Guard> {
        &w.guards[w.activities.iter().position(|a| a.name == point).unwrap()]
    }

    /// Nested decisions, a step after a decision's branch, and a jump from
    /// another decision to a step: each step's guard is the decisions that
    /// lead to it.
    #[test]
    fn each_step_is_guarded_by_the_decisions_that_lead_to_it() {
        let w = flow(
            r#"<FlowStep><asa1:CreatePoint PointNumber="P1" />
 <FlowStep.Next><FlowDecision Condition="[A]">
  <FlowDecision.True><FlowStep x:Name="__ReferenceID0"><asa1:CreatePoint PointNumber="P2" />
    <FlowStep.Next><FlowStep><asa1:CreatePoint PointNumber="P3" /></FlowStep></FlowStep.Next></FlowStep></FlowDecision.True>
  <FlowDecision.False><FlowDecision Condition="[B]" True="{x:Reference __ReferenceID0}">
    <FlowDecision.False><FlowStep><asa1:CreatePoint PointNumber="P4" />
      <FlowStep.Next><FlowDecision Condition="[C]"><FlowDecision.True><asa1:CreatePoint PointNumber="P5" /></FlowDecision.True></FlowDecision></FlowStep.Next>
    </FlowStep></FlowDecision.False></FlowDecision></FlowDecision.False>
 </FlowDecision></FlowStep.Next></FlowStep>"#,
        );
        assert_eq!(w.decisions.iter().map(|d| d.at).collect::<Vec<_>>(), [1, 3, 4], "the activities before each decision");
        assert!(w.decisions.iter().all(|d| d.followed));
        assert_eq!(guard_of(&w, "P1"), &Some(always()));
        let a_or_b = Some(vec![vec![(0, true)], vec![(1, true)]]);
        assert_eq!(guard_of(&w, "P2"), &a_or_b, "reached from A's True and by B's jump");
        assert_eq!(guard_of(&w, "P3"), &a_or_b, "the step after it follows");
        assert_eq!(guard_of(&w, "P4"), &Some(vec![vec![(0, false), (1, false)]]));
        assert_eq!(guard_of(&w, "P5"), &Some(vec![vec![(0, false), (1, false), (2, true)]]), "a step written straight into a branch");
    }

    /// A step that leads back to itself cannot be followed: nothing on or
    /// after the loop gets a guard, and its decision says so.
    #[test]
    fn a_loop_is_not_followed() {
        let w = flow(
            r#"<FlowStep><asa1:CreatePoint PointNumber="P1" />
 <FlowStep.Next><FlowStep x:Name="__ReferenceID0"><asa1:CreatePoint PointNumber="P2" />
  <FlowStep.Next><FlowDecision Condition="[A]">
   <FlowDecision.True><FlowStep><asa1:CreatePoint PointNumber="P3" /></FlowStep></FlowDecision.True>
   <FlowDecision.False><x:Reference>__ReferenceID0</x:Reference></FlowDecision.False>
  </FlowDecision></FlowStep.Next></FlowStep></FlowStep.Next></FlowStep>"#,
        );
        assert_eq!(guard_of(&w, "P1"), &Some(always()), "before the loop");
        assert_eq!(guard_of(&w, "P2"), &None);
        assert_eq!(guard_of(&w, "P3"), &None);
        assert!(!w.decisions[0].followed);
    }

    #[test]
    fn bad_xml_is_refused() {
        assert!(parse_workflow("<Activity>").is_err());
        assert!(parse_atc("not xml").is_err());
    }
}
