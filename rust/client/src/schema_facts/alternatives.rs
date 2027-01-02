//! What `anyOf` and `oneOf` say of a value in an OpenAPI 3.2 form besides its types (OAS 3.2.1
//! §4.24.4.2). A keyword with an entry that gives no type is ambiguous and says nothing. Any other
//! gives the codings of its entries, and the item schemas of those that admit an array, which are
//! the entries of an `anyOf` in turn.
use super::composition::{Entries, LocalFacts, Reading, local, read, read_branches};
use super::*;
use crate::form::FormReason;
use crate::form_description::ItemSchemas;

/// The types that a schema gives its value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Types {
    /// A reference that only leads back to a schema being read says nothing at all.
    Nothing,
    /// The schema gives no type, so it admits every one.
    Any,
    Only(u8),
}
impl Types {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nothing, one) | (one, Self::Nothing) | (Self::Any, one) | (one, Self::Any) => {
                one
            }
            (Self::Only(one), Self::Only(other)) => Self::Only(one & other),
        }
    }
    fn admits(self, ty: SchemaType) -> bool {
        matches!(self, Self::Only(mask) if mask & type_mask(&[ty]) != 0)
    }
}

/// One schema that was read.
struct Schema {
    node: NodeKey,
    /// The schemas that it refers to.
    targets: Vec<NodeKey>,
    /// What stands beside its reference says nothing.
    alone: bool,
}
impl Schema {
    fn entries(&self, value: &Value, keyword: &str) -> Vec<NodeKey> {
        let entries = value.get(keyword).filter(|_| !self.alone);
        let entries = entries.iter().filter_map(Value::elements).flatten();
        entries.map(|entry| key(&entry)).collect()
    }
}

/// The types of every schema that a value's schemas reach, its items' not included.
struct Alternatives {
    types: HashMap<NodeKey, Types>,
    /// Each schema after those that it reaches.
    order: Vec<Schema>,
    /// The ambiguous keywords.
    silent: HashSet<NodeKey>,
    /// The schemas that `false` leaves no value.
    prohibited: HashSet<NodeKey>,
}
impl Alternatives {
    /// All that the schemas hold must be well formed for `query`, also where it then counts for
    /// nothing.
    fn read(
        graph: &Graph,
        roots: &SchemaSelection,
        query: FactQuery<'_>,
        work: &mut FactWork<'_>,
        source: &Value,
    ) -> Result<Self, Diagnostic> {
        let Reading::Nodes(all) = read(graph, roots, None, work)? else {
            unreachable!("every entry is read")
        };
        for node in all {
            if graph.value(node).as_bool() != Some(false) {
                local(graph, &[node], query, work, source)?;
            }
        }
        let mut read = Self {
            types: HashMap::new(),
            order: Vec::new(),
            silent: HashSet::new(),
            prohibited: HashSet::new(),
        };
        read.add(graph, &roots.0, work)?;
        Ok(read)
    }

    fn add(
        &mut self,
        graph: &Graph,
        roots: &[NodeKey],
        work: &mut FactWork<'_>,
    ) -> Result<(), Diagnostic> {
        enum Step {
            Enter(NodeKey),
            Leave(Schema),
        }
        let mut pending: Vec<_> = roots.iter().map(|&n| Step::Enter(n)).collect();
        while let Some(step) = pending.pop() {
            match step {
                Step::Enter(node) => {
                    let value = graph.value(node);
                    work.charge(1, &value)?;
                    if self.types.contains_key(&node) {
                        continue;
                    }
                    self.types.insert(node, Types::Nothing);
                    let schema = schema(graph, node, &value, work)?;
                    let mut reached = schema.targets.clone();
                    for keyword in ["allOf", "oneOf", "anyOf"] {
                        reached.extend(schema.entries(&value, keyword));
                    }
                    pending.push(Step::Leave(schema));
                    pending.extend(reached.into_iter().map(Step::Enter));
                }
                Step::Leave(schema) => {
                    let types = self.of(graph, &schema, work)?;
                    self.types.insert(schema.node, types);
                    self.order.push(schema);
                }
            }
        }
        Ok(())
    }

    /// The types of one schema, from those of all that it reaches.
    fn of(
        &mut self,
        graph: &Graph,
        schema: &Schema,
        work: &mut FactWork<'_>,
    ) -> Result<Types, Diagnostic> {
        let value = graph.value(schema.node);
        let mut prohibited = value.as_bool() == Some(false);
        let mut types = Types::Nothing;
        for one in (schema.targets.iter().copied()).chain(schema.entries(&value, "allOf")) {
            types = types.and(self.types[&one]);
            prohibited |= self.prohibited.contains(&one);
        }
        for keyword in ["oneOf", "anyOf"] {
            let entries = schema.entries(&value, keyword);
            if entries.iter().any(|n| self.types[n] == Types::Any) {
                self.silent
                    .insert(key(&value.get(keyword).expect("it has entries")));
                continue;
            }
            let masks = entries.iter().filter_map(|n| match self.types[n] {
                Types::Only(mask) => Some(mask),
                _ => None,
            });
            if let Some(union) = masks.reduce(|one, other| one | other) {
                types = types.and(Types::Only(union));
                let holds =
                    |n: &NodeKey| self.types[n] != Types::Nothing && !self.prohibited.contains(n);
                prohibited |= !entries.iter().any(holds);
            }
        }
        if prohibited {
            self.prohibited.insert(schema.node);
            return Ok(Types::Only(0));
        }
        if schema.alone {
            return Ok(types);
        }
        let own = match local(graph, &[schema.node], FactQuery::Types, work, &value) {
            Ok((Some(FactValue::Types(types)), _)) => Types::Only(type_mask(&types)),
            Ok(_) => Types::Any,
            Err(error) if matches!(error.code(), Code::Cancelled | Code::Limit) => {
                return Err(error);
            }
            // Whoever asks for the types refuses a malformed one. It does constrain them.
            Err(_) => Types::Only(u8::MAX),
        };
        Ok(own.and(types))
    }

    /// The schemas of the value that count, or that `false` leaves it no value.
    fn nodes(
        &self,
        graph: &Graph,
        roots: &SchemaSelection,
        work: &mut FactWork<'_>,
    ) -> Result<Vec<NodeKey>, Diagnostic> {
        let entries = Entries::Except(&self.silent);
        let Reading::Nodes(mut nodes) = read_branches(graph, roots, entries, work)? else {
            unreachable!("no entry is chosen")
        };
        let holds = |node: &NodeKey| graph.value(*node).as_bool() != Some(false);
        if let Some(root) = (roots.0.iter()).find(|root| self.prohibited.contains(*root)) {
            let site = nodes.iter().find(|node| !holds(node)).unwrap_or(root);
            return Err(crate::schema::schema_error(
                &graph.value(*site),
                Code::UnsupportedSchema,
                SchemaReason::ProhibitingSchema,
            ));
        }
        nodes.retain(holds);
        Ok(nodes)
    }

    fn supply(
        &mut self,
        graph: &Graph,
        roots: &SchemaSelection,
        work: &mut FactWork<'_>,
    ) -> Result<Supply, Diagnostic> {
        let mut supplied: HashMap<NodeKey, Supply> = HashMap::new();
        for schema in std::mem::take(&mut self.order) {
            let value = graph.value(schema.node);
            work.charge(1, &value)?;
            let mut supply = Supply::default();
            let list = value.get("prefixItems").is_some() || value.get("items").is_some();
            if list && !schema.alone {
                supply.lists.push(schema.node);
            }
            for child in (schema.targets.iter().copied()).chain(schema.entries(&value, "allOf")) {
                // One that is still being read says nothing.
                if let Some(child) = supplied.get(&child) {
                    supply.add(child, work, &value)?;
                }
            }
            for keyword in ["oneOf", "anyOf"] {
                let Some(site) = value.get(keyword) else {
                    continue;
                };
                if self.silent.contains(&key(&site)) {
                    continue;
                }
                let entries = schema.entries(&value, keyword);
                let arrays = entries
                    .iter()
                    .filter(|n| self.types[*n].admits(SchemaType::Array));
                let arrays: Vec<_> = arrays.filter_map(|n| supplied.get(n)).collect();
                let Some(&first) = arrays.first() else {
                    continue;
                };
                if arrays.iter().any(|entry| entry.supplies_none()) {
                    continue;
                }
                for entry in &arrays {
                    work.charge(entry.len(), &site)?;
                }
                let mut given = first.clone();
                if arrays.iter().any(|entry| *entry != first) {
                    given.refusal.get_or_insert(Refusal::Differ);
                }
                if given.positional(graph) {
                    given.refusal.get_or_insert(Refusal::Positional);
                }
                given.typed.extend(items(graph, &given.lists));
                given.lists.clear();
                let all = [&given.typed[..], &given.open[..]].concat();
                self.add(graph, &all, work)?;
                if !all.iter().any(|n| matches!(self.types[n], Types::Only(_))) {
                    given.typed.clear();
                    given.open = all;
                }
                supply.add(&given, work, &value)?;
            }
            supplied.insert(schema.node, supply);
        }
        let mut supply = Supply::default();
        for root in &roots.0 {
            if let Some(root) = supplied.get(root) {
                supply.add(root, work, &graph.value(roots.0[0]))?;
            }
        }
        Ok(supply)
    }
}
/// Read what one schema refers to. Its items' schemas are met here for the first time.
fn schema(
    graph: &Graph,
    node: NodeKey,
    value: &Value,
    work: &mut FactWork<'_>,
) -> Result<Schema, Diagnostic> {
    graph.schemas.check(node, graph)?;
    let modern = (graph.schemas.scope(node)).is_some_and(|scope| scope.profile.modern());
    let mut targets = Vec::new();
    for (keyword, kind) in [
        ("$ref", SchemaReferenceKind::Ref),
        ("$dynamicRef", SchemaReferenceKind::DynamicRef),
    ] {
        let edge = value.get(keyword);
        if let Some(edge) = edge.filter(|_| keyword == "$ref" || (modern && !work.skip_dynamic)) {
            let target = graph.schema_target(node, key(&edge), kind, work.cancellation)?;
            if target.dynamic {
                return Err(crate::schema::schema_error(
                    &edge,
                    Code::UnsupportedSchema,
                    SchemaReason::RequiresDynamicScope,
                ));
            }
            targets.push(target.target);
        }
    }
    let only = || value.members().is_some_and(|m| m.len() == targets.len());
    let alone = !targets.is_empty() && (!modern || only());
    Ok(Schema {
        node,
        targets,
        alone,
    })
}
fn items(graph: &Graph, lists: &[NodeKey]) -> Vec<NodeKey> {
    let items = lists.iter().filter_map(|&n| graph.value(n).get("items"));
    items.map(|v| key(&v)).collect()
}

/// Why the items that `anyOf` or `oneOf` give are not read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Refusal {
    Differ,
    Positional,
}
/// The schemas of an array's items that one of its schemas supplies.
#[derive(Clone, Default, PartialEq, Eq)]
struct Supply {
    /// The schemas that hold them themselves, outside `anyOf` and `oneOf`.
    lists: Vec<NodeKey>,
    /// Those that an `anyOf` or `oneOf` gives with a type.
    typed: Vec<NodeKey>,
    /// Those that one gives without. They are its ambiguous entries, so only that they are there
    /// counts: the item has a schema, which admits every type.
    open: Vec<NodeKey>,
    refusal: Option<Refusal>,
}
impl Supply {
    fn len(&self) -> usize {
        self.lists.len() + self.typed.len() + self.open.len()
    }
    fn supplies_none(&self) -> bool {
        self.len() == 0 && self.refusal.is_none()
    }
    fn positional(&self, graph: &Graph) -> bool {
        (self.lists.iter()).any(|&n| graph.value(n).get("prefixItems").is_some())
    }
    fn add(&mut self, other: &Self, work: &mut FactWork<'_>, at: &Value) -> Result<(), Diagnostic> {
        work.charge(self.len() + other.len(), at)?;
        for (own, more) in [
            (&mut self.lists, &other.lists),
            (&mut self.typed, &other.typed),
            (&mut self.open, &other.open),
        ] {
            own.extend(more);
            own.sort_unstable();
            own.dedup();
        }
        self.refusal = self.refusal.or(other.refusal);
        Ok(())
    }
}

/// The coding of a value whose schemas hold `anyOf` or `oneOf`.
pub(crate) fn coding(
    graph: &Graph,
    roots: &SchemaSelection,
    work: &mut FactWork<'_>,
    source: &Value,
) -> Result<LocalFacts, Diagnostic> {
    let query = FactQuery::EffectiveEncoding;
    let nodes = Alternatives::read(graph, roots, query, work, source)?.nodes(graph, roots, work)?;
    local(graph, &nodes, query, work, source)
}

/// The item schemas of an array whose schemas hold `anyOf`, `oneOf` or several lists. An empty one
/// needs none, so there they are not read.
pub(crate) fn item_schemas(
    graph: &Graph,
    roots: &SchemaSelection,
    work: &mut FactWork<'_>,
    source: &Value,
    empty: bool,
) -> Result<ItemSchemas, Diagnostic> {
    let mut read = Alternatives::read(graph, roots, FactQuery::Items, work, source)?;
    read.nodes(graph, roots, work)?;
    if empty {
        return Ok(ItemSchemas::Uniform(SchemaSelection::default()));
    }
    let supply = read.supply(graph, roots, work)?;
    let positional = supply.positional(graph);
    let given = supply.typed.len() + supply.open.len();
    match supply.refusal {
        Some(Refusal::Differ) => Err(crate::schema::schema_error(
            source,
            Code::UnsupportedSchema,
            SchemaReason::ConflictingFacts,
        )),
        Some(Refusal::Positional) => Err(structured(source)),
        None if positional && given > 0 => Err(structured(source)),
        None if positional => {
            let lists = supply.lists.into_iter().map(|n| graph.value(n));
            Ok(ItemSchemas::Positional(lists.collect()))
        }
        None => {
            let mut nodes = items(graph, &supply.lists);
            nodes.extend(supply.typed);
            // A schema that also counts elsewhere is not only an ambiguous entry.
            let counted: HashSet<_> = nodes.iter().copied().collect();
            let mut open = supply.open;
            open.retain(|node| !counted.contains(node));
            nodes.extend(&open);
            Ok(ItemSchemas::Uniform(SchemaSelection(nodes, open)))
        }
    }
}
/// The items of one array have schemas of their own by position.
pub(crate) fn structured(source: &Value) -> Diagnostic {
    let reason = DiagnosticReason::Form(FormReason::StructuredMultipart);
    source.error(Code::UnsupportedMedia).reasoned(reason)
}
