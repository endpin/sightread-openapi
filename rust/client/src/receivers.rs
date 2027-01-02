// Adapted from the OpenBindings OpenAPI implementation. Copyright 2026 The OpenBindings Authors.
//! Inspect provider-initiated interactions in admitted OpenAPI 3.x resources.
//! Discovery performs no retrieval or expression evaluation. Target evaluation is explicit.
//! Names, keys and pointers can contain sensitive source text.
mod target;
use crate::{
    Diagnostic, Document, Limits,
    diagnostics::Code,
    exact::{Value, ValueKind},
    graph::{ReferenceKind, ResolvedReference, ResourceHandle},
    inspect::{Edition, Method},
};
use std::collections::{BTreeMap, VecDeque};
pub use target::{Exchange, Fields, TargetError};

/// Location in this reading only. No retrieval URL or source bytes are included.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Site {
    /// Admission ordinal in Document::resources(). The entry may have any ordinal. Repeated identities
    /// coalesced during admission share one ordinal.
    pub resource: usize,
    /// Escaped JSON Pointer in that resource.
    pub pointer: String,
}

/// A callback's enclosing operation. The same operation may occur at several mounts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Parent {
    /// Operation in the entry's Paths, regardless of binding eligibility.
    Path {
        /// Mounted path.
        path: String,
        /// Exact wire method.
        method: String,
        /// Operation Object, possibly in another resource.
        site: Site,
    },
    /// Index of the enclosing receiver method in this inventory.
    Receiver(usize),
}

/// One webhook name or one use of a named callback, including unresolved uses.
#[derive(Debug, Eq, PartialEq)]
pub struct Declaration {
    /// Zero-based member in Paths when the parent is mounted there.
    pub path_member: Option<usize>,
    /// Zero-based member in the callbacks or webhooks map of this snapshot.
    pub member: usize,
    /// Name exactly as written.
    pub name: String,
    /// Location of the name's value at the use site.
    pub site: Site,
    /// Absent for a top-level webhook.
    pub parent: Option<Parent>,
}

/// One method declaration, without any claim that a binding can be projected.
#[derive(Debug, Eq, PartialEq)]
pub struct Receiver {
    /// Zero-based member in the resolved Callback Object, including extensions.
    /// Absent on an independent webhook. For local inspection only.
    pub expression_member: Option<usize>,
    /// Index in [`Inventory::declarations`].
    pub declaration: usize,
    /// Callback key as written, absent for webhooks. Never evaluated.
    pub expression: Option<String>,
    /// Path Item use site, including when it is a reference.
    pub path_item: Site,
    /// Path-level parameters, potentially inherited from a referenced Path Item.
    /// This identifies the declaration only, before applying operation overrides.
    pub path_parameters: Option<Site>,
    /// Operation-level parameters, if declared. Values remain unassessed.
    pub operation_parameters: Option<Site>,
    /// Exact HTTP method token.
    pub method: String,
    /// Operation Object after resolving Path Item references.
    pub site: Site,
}

/// A site where discovery could not determine all methods or nested callbacks.
#[derive(Debug, Eq, PartialEq)]
pub struct Deferred {
    /// Index in [`Inventory::declarations`] when known.
    pub declaration: Option<usize>,
    /// Failing location, or the use site if no closer location was available.
    pub site: Site,
    /// Client diagnostic category. A cycle also covers repeated nested operations.
    pub code: Code,
}

/// A snapshot in source order, webhooks before Paths, nested callbacks breadth first.
/// Indices are local to this report. Never use them as durable correspondence keys.
#[derive(Debug, Eq, PartialEq)]
pub struct Inventory {
    /// Edition of the inspected document.
    pub edition: Edition,
    /// Named declarations, independent of the number of methods.
    pub declarations: Vec<Declaration>,
    /// Discovered methods. Value contracts and deployment remain unassessed.
    pub methods: Vec<Receiver>,
    /// Nonempty means discovery is partial. A site's absence then proves nothing.
    pub deferred: Vec<Deferred>,
}

/// Failure of the entire inspection. Local failures are recorded in the inventory.
#[derive(Debug)]
pub enum Error {
    /// No supported OpenAPI 3.x edition.
    Edition,
    /// The supplied stop predicate requested cancellation.
    Cancelled,
    /// Descriptor work exceeded (limit, attempted).
    Work(usize, usize),
    /// Number of receiver operations exceeded (limit, attempted).
    Methods(usize, usize),
    /// The retained rows exceed the caller's byte budget.
    ResultLimit,
}

/// Read the document without requiring any callable Paths operation.
/// A missing or unresolved reference does not erase unrelated methods.
/// Use the same limits as admission or smaller ones.
pub fn inventory(
    doc: &Document,
    limits: &Limits,
    bytes: usize,
    control: &dyn Fn() -> bool,
) -> Result<Inventory, Error> {
    if control() {
        return Err(Error::Cancelled);
    }
    let kind = doc.edition().map_err(|_| Error::Edition)?;
    if kind == Edition::Swagger20 {
        return Err(Error::Edition);
    }
    let mut scan = Scan {
        kind,
        doc,
        control,
        work: limits.descriptor_work,
        operations: limits.operations,
        reference_steps: limits.reference_steps,
        steps: 0,
        bytes,
        resources: doc
            .resources()
            .enumerate()
            .map(|(i, r)| (r.root().source_context().id, (i, r)))
            .collect(),
        pending: VecDeque::new(),
        report: Inventory {
            edition: kind,
            declarations: vec![],
            methods: vec![],
            deferred: vec![],
        },
    };
    scan.run()?;
    if control() {
        return Err(Error::Cancelled);
    }
    Ok(scan.report)
}

struct Scan<'a> {
    kind: Edition,
    doc: &'a Document,
    control: &'a dyn Fn() -> bool,
    work: usize,
    operations: usize,
    reference_steps: usize,
    steps: usize,
    bytes: usize,
    resources: BTreeMap<usize, (usize, ResourceHandle)>,
    pending: VecDeque<(usize, Value)>,
    report: Inventory,
}

enum Mount<'a> {
    Path(&'a str, usize),
    Receiver(usize, Option<(&'a str, usize)>),
}
impl Mount<'_> {
    fn declaration(&self) -> Option<usize> {
        match self {
            Self::Path(..) => None,
            Self::Receiver(id, _) => Some(*id),
        }
    }
}

impl Scan<'_> {
    fn tick(&mut self) -> Result<(), Error> {
        self.spend(1)
    }
    fn spend(&mut self, steps: usize) -> Result<(), Error> {
        if (self.control)() {
            return Err(Error::Cancelled);
        }
        if steps > self.work - self.steps {
            return Err(Error::Work(self.work, self.steps.saturating_add(steps)));
        }
        self.steps += steps;
        Ok(())
    }
    fn charge<R>(&mut self, text: usize) -> Result<(), Error> {
        self.bytes = self
            .bytes
            .checked_sub(size_of::<R>().saturating_add(text))
            .ok_or(Error::ResultLimit)?;
        Ok(())
    }
    fn site(&self, value: &Value) -> Site {
        Site {
            resource: self.resources[&value.source_context().id].0,
            pointer: value.location().pointer,
        }
    }
    fn defer(&mut self, declaration: Option<usize>, site: Site, code: Code) -> Result<(), Error> {
        self.charge::<Deferred>(site.pointer.len())?;
        self.report.deferred.push(Deferred {
            declaration,
            site,
            code,
        });
        Ok(())
    }
    fn failure(
        &mut self,
        declaration: Option<usize>,
        at: &Value,
        error: &Diagnostic,
    ) -> Result<(), Error> {
        let site = error
            .source_context()
            .zip(error.location())
            .and_then(|(src, loc)| {
                Some(Site {
                    resource: self.resources.get(&src.id)?.0,
                    pointer: loc.pointer.clone(),
                })
            })
            .unwrap_or_else(|| self.site(at));
        self.defer(declaration, site, error.code())
    }
    fn run(&mut self) -> Result<(), Error> {
        let root = self.doc.root();
        if let Some(hooks) = root.get("webhooks") {
            if let Some(entries) = hooks.members().filter(|_| self.kind != Edition::OpenApi30) {
                for (member, (name, item)) in entries.enumerate() {
                    self.tick()?;
                    let id = self.declare(name, &item, None, None, member)?;
                    self.item(&item, Mount::Receiver(id, None))?;
                }
            } else {
                self.defer(None, self.site(&hooks), Code::InvalidDeclaration)?;
            }
        }
        if let Some(paths) = root.get("paths") {
            if let Some(entries) = paths.members() {
                for (member, (path, item)) in entries.enumerate() {
                    self.tick()?;
                    if path.starts_with('/') {
                        self.item(&item, Mount::Path(path, member))?;
                    } else if !path.starts_with("x-") {
                        self.defer(None, self.site(&item), Code::InvalidDeclaration)?;
                    }
                }
            } else {
                self.defer(None, self.site(&paths), Code::InvalidDeclaration)?;
            }
        }
        while let Some((id, callbacks)) = self.pending.pop_front() {
            self.callbacks(&callbacks, Parent::Receiver(id), None)?;
        }
        Ok(())
    }
    fn declare(
        &mut self,
        name: &str,
        value: &Value,
        parent: Option<&Parent>,
        path_member: Option<usize>,
        member: usize,
    ) -> Result<usize, Error> {
        let site = self.site(value);
        let extra = match parent {
            Some(Parent::Path { path, method, site }) => {
                path.len() + method.len() + site.pointer.len()
            }
            _ => 0,
        };
        self.charge::<Declaration>(site.pointer.len() + name.len() + extra)?;
        let index = self.report.declarations.len();
        self.report.declarations.push(Declaration {
            path_member,
            member,
            name: name.into(),
            site,
            parent: parent.cloned(),
        });
        Ok(index)
    }
    fn resolve(&self, value: &Value, kind: ReferenceKind) -> Result<ResolvedReference, Diagnostic> {
        let resource = &self.resources[&value.source_context().id].1;
        let site = resource.protocol_at(&value.location().pointer, kind)?;
        self.doc.resolve_protocol(&site)
    }
    fn callbacks(
        &mut self,
        callbacks: &Value,
        parent: Parent,
        path_member: Option<usize>,
    ) -> Result<(), Error> {
        let Some(entries) = callbacks.members() else {
            let declaration = match parent {
                Parent::Receiver(index) => Some(self.report.methods[index].declaration),
                Parent::Path { .. } => None,
            };
            return self.defer(declaration, self.site(callbacks), Code::InvalidDeclaration);
        };
        for (member, (name, obj)) in entries.enumerate() {
            self.tick()?;
            let id = self.declare(name, &obj, Some(&parent), path_member, member)?;
            let callback = if obj.get("$ref").is_some() {
                match self.resolve(&obj, ReferenceKind::Callback) {
                    Ok(found) => {
                        self.spend(found.chain.len())?;
                        found.target
                    }
                    Err(e) => {
                        self.spend(self.reference_steps)?;
                        self.failure(Some(id), &obj, &e)?;
                        continue;
                    }
                }
            } else {
                obj
            };
            if let Some(expressions) = callback.members() {
                for (index, (key, item)) in expressions.enumerate() {
                    self.tick()?;
                    if !key.starts_with("x-") {
                        self.item(&item, Mount::Receiver(id, Some((key, index))))?;
                    }
                }
            } else {
                self.defer(Some(id), self.site(&callback), Code::InvalidDeclaration)?;
            }
        }
        Ok(())
    }

    fn item(&mut self, item: &Value, mount: Mount<'_>) -> Result<(), Error> {
        let id = mount.declaration();
        let mut conflicts = std::collections::BTreeSet::new();
        let chain = if item.get("$ref").is_some() {
            match self.resolve(item, ReferenceKind::PathItem) {
                Err(e) => {
                    self.spend(self.reference_steps)?;
                    return self.failure(id, item, &e);
                }
                Ok(found) => {
                    for conflict in found.path_item_conflicts {
                        self.tick()?;
                        conflicts.insert(conflict.method.as_str().to_owned());
                        self.failure(id, item, &conflict.diagnostic)?;
                    }
                    found.chain
                }
            }
        } else {
            vec![item.clone()]
        };
        // A shared-field conflict already refuses the chain during resolution.
        // Keep the declaration site even if the operation lives on a different layer.
        let mut path_parameters = None;
        let mut connect = false;
        for layer in &chain {
            self.tick()?;
            // The client's callable method index deliberately omits CONNECT,
            // so its conflict list omits this method as well.
            if self.kind == Edition::OpenApi32
                && let Some(op) = layer
                    .get("additionalOperations")
                    .and_then(|a| a.get("CONNECT"))
            {
                if connect && conflicts.insert("CONNECT".to_owned()) {
                    self.defer(id, self.site(&op), Code::AmbiguousReference)?;
                }
                connect = true;
            }
            if let Some(parameters) = layer.get("parameters") {
                path_parameters = Some(self.site(&parameters));
            }
        }
        for layer in chain {
            let Some(fields) = layer.members() else {
                return self.defer(id, self.site(&layer), Code::InvalidDeclaration);
            };
            for (key, value) in fields {
                self.tick()?;
                match key {
                    "additionalOperations" if self.kind == Edition::OpenApi32 => {
                        let Some(operations) = value.members() else {
                            self.defer(id, self.site(&value), Code::InvalidDeclaration)?;
                            continue;
                        };
                        for (token, operation) in operations {
                            self.tick()?;
                            if !matches!(Method::from_token(token), Ok(Method::Extension(_))) {
                                self.defer(id, self.site(&operation), Code::InvalidDeclaration)?;
                            } else if !conflicts.contains(token) {
                                self.operation(
                                    &mount,
                                    item,
                                    path_parameters.as_ref(),
                                    token,
                                    &operation,
                                )?;
                            }
                        }
                    }
                    "parameters" | "servers" | "summary" | "description" | "$ref" => {}
                    _ if key.starts_with("x-") => {}
                    _ => {
                        let Some(method) = Method::parse(key).filter(|m| {
                            !key.bytes().any(|b| b.is_ascii_uppercase())
                                && (*m != Method::Query || self.kind == Edition::OpenApi32)
                        }) else {
                            self.defer(id, self.site(&value), Code::InvalidDeclaration)?;
                            continue;
                        };
                        if !conflicts.contains(method.as_str()) {
                            self.operation(
                                &mount,
                                item,
                                path_parameters.as_ref(),
                                method.as_str(),
                                &value,
                            )?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn operation(
        &mut self,
        mount: &Mount<'_>,
        item: &Value,
        path_parameters: Option<&Site>,
        token: &str,
        op: &Value,
    ) -> Result<(), Error> {
        if op.kind() != ValueKind::Object || op.get("$ref").is_some() {
            return self.defer(mount.declaration(), self.site(op), Code::InvalidDeclaration);
        }
        let nested = op.get("callbacks");
        match *mount {
            Mount::Path(path, member) => {
                if let Some(callbacks) = nested {
                    self.callbacks(
                        &callbacks,
                        Parent::Path {
                            path: path.into(),
                            method: token.into(),
                            site: self.site(op),
                        },
                        Some(member),
                    )?;
                }
            }
            Mount::Receiver(declaration, entry) => {
                let expression = entry.map(|(key, _)| key);
                let site = self.site(op);
                // Only ancestors of this use count. Two mounts of one operation
                // represent distinct provider consumption points.
                let mut cursor = declaration;
                while let Some(Parent::Receiver(parent)) = self.report.declarations[cursor].parent {
                    self.tick()?;
                    let previous = &self.report.methods[parent];
                    if previous.site == site {
                        return self.defer(Some(declaration), site, Code::ReferenceCycle);
                    }
                    cursor = previous.declaration;
                }
                let index = self.report.methods.len();
                if index >= self.operations {
                    return Err(Error::Methods(self.operations, index.saturating_add(1)));
                }
                let path_item = self.site(item);
                let operation_parameters = op.get("parameters").map(|v| self.site(&v));
                self.charge::<Receiver>(
                    path_item.pointer.len()
                        + path_parameters.map_or(0, |p| p.pointer.len())
                        + operation_parameters.as_ref().map_or(0, |p| p.pointer.len())
                        + site.pointer.len()
                        + token.len()
                        + expression.map_or(0, str::len),
                )?;
                self.report.methods.push(Receiver {
                    expression_member: entry.map(|(_, index)| index),
                    declaration,
                    expression: expression.map(str::to_owned),
                    path_item,
                    path_parameters: path_parameters.cloned(),
                    operation_parameters,
                    method: token.into(),
                    site,
                });
                if let Some(callbacks) = nested {
                    self.pending.push_back((index, callbacks));
                }
            }
        }
        Ok(())
    }
}

/// A callback use in a chain rooted at a Paths operation. The expression is a source key,
/// never a URL supplied by a caller as a substitute for that key.
#[derive(Clone, Copy)]
pub struct CallbackStep<'a> {
    /// Exact name on the parent operation.
    pub name: &'a str,
    /// Exact Callback Object field name, including any braces.
    pub expression: &'a str,
    /// Wire method, including the case of extension methods.
    pub method: &'a str,
}

/// Receiver inspection tied to the exact source graph that was scanned.
/// Source fragments and expression keys may be sensitive.
pub struct Catalog<'a> {
    document: &'a Document,
    rows: Inventory,
}

/// A use and its resolved operation. The operation retains the exact
/// requestBody and responses, including references, headers and media.
/// The URL key may be in a resource different from the resolved operation.
pub struct Interaction<'a> {
    /// Method including links to path and operation parameter declarations.
    pub receiver: &'a Receiver,
    /// Named use on the parent.
    pub declaration: &'a Declaration,
    /// Resource of the callback expression, retaining its description base.
    pub expression_resource: ResourceHandle,
    /// Resource of the target operation.
    pub operation_resource: ResourceHandle,
    /// Operation object before any schema projection.
    pub operation: Value,
}

impl<'a> Catalog<'a> {
    /// Inspect supplied resources without acquiring or invoking anything.
    pub fn inspect(
        document: &'a Document,
        limits: &Limits,
        bytes: usize,
        stop: &dyn Fn() -> bool,
    ) -> Result<Self, Error> {
        Ok(Self {
            document,
            rows: inventory(document, limits, bytes, stop)?,
        })
    }
    /// Declarations, methods and local resolution failures, in source order.
    pub fn rows(&self) -> &Inventory {
        &self.rows
    }

    /// Detach the location-only inventory without retaining the document.
    pub fn into_rows(self) -> Inventory {
        self.rows
    }

    /// Inspect a callback by its ordinal in this snapshot. Webhooks and
    /// nonexistent methods have no callback interaction.
    pub fn callback(&self, index: usize) -> Option<Interaction<'_>> {
        let receiver = self.rows.methods.get(index)?;
        receiver.expression.as_ref()?;
        let declaration = self.rows.declarations.get(receiver.declaration)?;
        let expression_resource = self.document.resources().nth(receiver.path_item.resource)?;
        let operation_resource = self.document.resources().nth(receiver.site.resource)?;
        let operation = operation_resource
            .root()
            .pointer(&receiver.site.pointer)
            .ok()?;
        Some(Interaction {
            receiver,
            declaration,
            expression_resource,
            operation_resource,
            operation,
        })
    }

    /// Select a use by its full lineage. An empty chain, a partial match or
    /// multiple matches cannot select a callback. No operationId fallback.
    /// Check deferred rows separately when interpreting a missing result.
    pub fn select(
        &self,
        path: &str,
        method: &str,
        steps: &[CallbackStep<'_>],
    ) -> Option<Interaction<'_>> {
        let mut matches = self.rows.methods.iter().enumerate().filter(|(_, last)| {
            let mut receiver = *last;
            for (offset, step) in steps.iter().enumerate().rev() {
                let declaration = &self.rows.declarations[receiver.declaration];
                if receiver.method != step.method
                    || declaration.name != step.name
                    || receiver.expression.as_deref() != Some(step.expression)
                {
                    return false;
                }
                match &declaration.parent {
                    Some(Parent::Path {
                        path: p, method: m, ..
                    }) => return offset == 0 && p == path && m == method,
                    Some(Parent::Receiver(i)) => receiver = &self.rows.methods[*i],
                    None => return false,
                }
            }
            false
        });
        let (index, _) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        self.callback(index)
    }
}
