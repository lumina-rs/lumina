//! Holds `docs/reference/LIMITS.md` and the code's limits together.
//!
//! A limit caps a count, size, retry or age. Each one has to say what it
//! bounds, in that resource's unit, and where its value comes from; the
//! register is where that is written down, and this test keeps it true. It
//! walks the crate's module tree from `src/lib.rs` as rustc resolves it, test
//! modules excluded, and fails when:
//!
//! - a constant whose name marks it a limit has no register entry;
//! - an entry's constant is gone, or its value differs from the code;
//! - an entry lacks a field, names a test that does not exist, or rests its
//!   value on "typical use";
//! - the count of underived or untested entries moved off its ceiling;
//! - a cap is written inline (`for _ in 0..16`, `.min(4096)`, `max_x: 64`)
//!   rather than as a named constant, and is not in the literal allowlist;
//! - a GPU texture or buffer is created outside `backend::allocate`, which
//!   holds every size against the device's limits, at a site not yet listed
//!   in [`UNCHECKED_CREATIONS`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use quote::ToTokens;
use syn::visit::{self, Visit};

const REGISTER: &str = "docs/reference/LIMITS.md";
const LITERAL_ALLOWLIST: &str = "tests/limit_literal_allowlist.txt";

/// Name segments that mark a numeric constant as a limit. A constant named
/// with one must have a register entry; others may have one, and are then
/// held to it.
const LIMIT_WORDS: &[&str] = &[
    "MAX", "MAXIMUM", "CAPACITY", "LIMIT", "BUDGET", "POOL", "SLOTS", "ATTEMPTS", "RETRIES",
    "HISTORY", "BUCKET", "BUCKETS", "ENTRIES", "SCREENS", "FRAMES", "AGE", "SPAN", "WORKERS",
    "INTERVAL", "TIMEOUT",
];

/// Types a limit can have: a number, a duration, or an array of numbers.
const NUMERIC_TYPES: &[&str] = &[
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "Duration",
];

/// Methods and free functions whose literal argument is a cap.
const CAP_CALLS: &[&str] = &["min", "max", "clamp", "take"];

/// Struct-literal field names that hold a cap.
const CAP_FIELDS: &[&str] = &["max", "capacity", "limit", "budget"];

/// Phrases that stand in for a derivation without being one.
const NOT_A_DERIVATION: &[&str] = &[
    "typical",
    "sufficient",
    "most use cases",
    "realistic",
    "should be enough",
    "plenty",
];

/// The fields every entry carries, in the order the register writes them.
const FIELDS: [&str; 6] = [
    "Value",
    "Unit",
    "Bounds",
    "Derived from",
    "Past it",
    "Tested by",
];

/// Entries whose value has no derivation yet. Lowered as limits are derived;
/// never raised, so a new limit cannot join the debt.
const UNDERIVED_CEILING: usize = 17;

/// Entries no test drives past their limit. Lowered as tests are written;
/// never raised.
const UNTESTED_CEILING: usize = 20;

/// The module that creates every GPU texture and buffer.
const ALLOCATE: &str = "src/backend/allocate.rs";

/// wgpu's resource-creating `Device` methods. Each takes one descriptor, which
/// tells them from same-named methods of other types.
const CREATION_METHODS: &[&str] = &["create_texture", "create_buffer", "create_buffer_init"];

/// Sites, as file and enclosing item, that still create a GPU resource without
/// `backend::allocate`. Shortened as sites move into it; never lengthened.
const UNCHECKED_CREATIONS: &[(&str, &str)] = &[
    ("src/backend/gradients.rs", "GrowableTable::allocate"),
    ("src/backend/materials.rs", "MaterialBuffer::grow_buffer"),
    ("src/backend/materials.rs", "MaterialBuffer::new"),
    ("src/backend/materials.rs", "ShadowBuffer::new"),
    ("src/backend/materials.rs", "ShadowBuffer::sync"),
    ("src/backend/pipelines/bloom.rs", "BloomChain::new"),
    (
        "src/backend/pipelines/dual_filter.rs",
        "DualFilterPipeline::ensure_pyramid",
    ),
    (
        "src/backend/pipelines/material.rs",
        "MaterialPipeline::create_dynamic_uniforms",
    ),
    (
        "src/backend/polygon_buffer.rs",
        "PolygonBuffer::grow_buffer",
    ),
    ("src/backend/polygon_buffer.rs", "PolygonBuffer::new"),
    (
        "src/backend/readback.rs",
        "TextureReadback::with_bytes_per_pixel",
    ),
    ("src/backend/render_targets.rs", "DepthStencilBuffer::new"),
    (
        "src/backend/render_targets.rs",
        "DepthStencilBuffer::resize",
    ),
    ("src/backend/render_targets.rs", "RenderTarget::new"),
    ("src/backend/style_buffer.rs", "StyleBuffer::grow_buffer"),
    ("src/backend/style_buffer.rs", "StyleBuffer::new"),
    ("src/backend/textures.rs", "StreamingTexture::new"),
    ("src/backend/textures.rs", "TextureArray::new"),
    ("src/backend/textures.rs", "TextureManager::load_compressed"),
    (
        "src/backend/textures.rs",
        "TextureManager::load_float_image",
    ),
    (
        "src/backend/textures.rs",
        "TextureManager::load_rgba_with_options",
    ),
    ("src/backend/textures.rs", "TextureManager::resize"),
    ("src/backend/textures.rs", "TextureStagingBuffer::new"),
    (
        "src/compositor/compositor.rs",
        "Compositor::new_with_options",
    ),
    (
        "src/compositor/compositor.rs",
        "Compositor::prewarm_pipelines",
    ),
    (
        "src/compositor/overlay.rs",
        "OverlayCompositor::create_texture",
    ),
    ("src/compositor/region_blur_pool.rs", "create_texture_array"),
    (
        "src/compositor/region_blur_pool.rs",
        "RegionBlurPool::ensure_history_texture",
    ),
    ("src/compositor/resources.rs", "AlphaMaskTarget::new"),
    ("src/compositor/resources.rs", "InstanceBuffer::grow_buffer"),
    ("src/compositor/resources.rs", "InstanceBuffer::new"),
    (
        "src/compositor/resources.rs",
        "ViewTreeTarget::with_mip_levels",
    ),
    ("src/text/atlas.rs", "GlyphAtlas::create_texture"),
    ("src/text/sdf_atlas.rs", "SdfAtlas::create_texture"),
];

/// A `const` or `static` in the crate, keyed by its scope within its file.
#[derive(Debug)]
struct Constant {
    file: String,
    key: String,
    value: String,
    line: usize,
    limit_shaped: bool,
}

/// A literal cap written inline, keyed by its file, its enclosing item and
/// its shape (`for _ in 0..16`, `.min(4096)`, `max_x: 64`).
#[derive(Debug)]
struct InlineCap {
    file: String,
    scope: String,
    shape: String,
    line: usize,
}

/// A GPU texture or buffer created outside [`ALLOCATE`].
#[derive(Debug)]
struct Creation {
    file: String,
    scope: String,
    method: String,
    line: usize,
}

#[derive(Debug, Default)]
struct Scan {
    constants: Vec<Constant>,
    inline_caps: Vec<InlineCap>,
    creations: Vec<Creation>,
    /// Names of every `#[test]` function in `src/` and `tests/`.
    tests: BTreeSet<String>,
}

/// An out-of-line `mod name;` found while scanning a file.
struct ChildModule {
    name: String,
    path_attr: Option<String>,
    inline_mods: Vec<String>,
    test_only: bool,
}

struct Scanner<'s> {
    file: String,
    scope: Vec<String>,
    inline_mods: Vec<String>,
    test_depth: usize,
    scan: &'s mut Scan,
    children: Vec<ChildModule>,
}

impl<'s> Scanner<'s> {
    fn new(file: String, test_only: bool, scan: &'s mut Scan) -> Self {
        Self {
            file,
            scope: Vec::new(),
            inline_mods: Vec::new(),
            test_depth: usize::from(test_only),
            scan,
            children: Vec::new(),
        }
    }

    fn in_test(&self) -> bool {
        self.test_depth > 0
    }

    fn scoped(&mut self, attrs: &[syn::Attribute], name: String, body: impl FnOnce(&mut Self)) {
        let test = is_test_only(attrs);
        self.test_depth += usize::from(test);
        self.scope.push(name);
        body(self);
        self.scope.pop();
        self.test_depth -= usize::from(test);
    }

    fn record_test(&mut self, attrs: &[syn::Attribute], ident: &syn::Ident) {
        let is_test = attrs.iter().any(|attr| {
            attr.path()
                .segments
                .last()
                .is_some_and(|s| s.ident.to_string().ends_with("test"))
        });
        if is_test {
            self.scan.tests.insert(ident.to_string());
        }
    }

    fn constant(
        &mut self,
        attrs: &[syn::Attribute],
        ident: &syn::Ident,
        ty: &syn::Type,
        expr: &syn::Expr,
    ) {
        if self.in_test() || is_test_only(attrs) {
            return;
        }
        let name = ident.to_string();
        let mut key = self.scope.clone();
        key.push(name.clone());
        self.scan.constants.push(Constant {
            file: self.file.clone(),
            key: key.join("::"),
            value: tokens(expr),
            line: ident.span().start().line,
            limit_shaped: is_numeric(ty) && is_limit_name(&name),
        });
    }

    fn inline_cap(&mut self, shape: String, span: proc_macro2::Span) {
        if self.in_test() {
            return;
        }
        self.scan.inline_caps.push(InlineCap {
            file: self.file.clone(),
            scope: self.scope_key(),
            shape,
            line: span.start().line,
        });
    }

    fn scope_key(&self) -> String {
        if self.scope.is_empty() {
            "-".to_owned()
        } else {
            self.scope.join("::")
        }
    }
}

impl<'ast> Visit<'ast> for Scanner<'_> {
    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let name = module.ident.to_string();
        if module.content.is_none() {
            self.children.push(ChildModule {
                name,
                path_attr: path_attr(&module.attrs),
                inline_mods: self.inline_mods.clone(),
                test_only: self.in_test() || is_test_only(&module.attrs),
            });
            return;
        }
        self.inline_mods.push(name.clone());
        self.scoped(&module.attrs, name, |s| visit::visit_item_mod(s, module));
        self.inline_mods.pop();
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.record_test(&item.attrs, &item.sig.ident);
        self.scoped(&item.attrs, item.sig.ident.to_string(), |s| {
            visit::visit_item_fn(s, item);
        });
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.record_test(&item.attrs, &item.sig.ident);
        self.scoped(&item.attrs, item.sig.ident.to_string(), |s| {
            visit::visit_impl_item_fn(s, item);
        });
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        self.scoped(&item.attrs, item.sig.ident.to_string(), |s| {
            visit::visit_trait_item_fn(s, item);
        });
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        self.scoped(&item.attrs, type_name(&item.self_ty), |s| {
            visit::visit_item_impl(s, item);
        });
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        self.scoped(&item.attrs, item.ident.to_string(), |s| {
            visit::visit_item_trait(s, item);
        });
    }

    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        self.constant(&item.attrs, &item.ident, &item.ty, &item.expr);
        visit::visit_item_const(self, item);
    }

    fn visit_impl_item_const(&mut self, item: &'ast syn::ImplItemConst) {
        self.constant(&item.attrs, &item.ident, &item.ty, &item.expr);
        visit::visit_impl_item_const(self, item);
    }

    fn visit_trait_item_const(&mut self, item: &'ast syn::TraitItemConst) {
        if let Some((_, expr)) = &item.default {
            self.constant(&item.attrs, &item.ident, &item.ty, expr);
        }
        visit::visit_trait_item_const(self, item);
    }

    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        self.constant(&item.attrs, &item.ident, &item.ty, &item.expr);
        visit::visit_item_static(self, item);
    }

    fn visit_expr_for_loop(&mut self, expr: &'ast syn::ExprForLoop) {
        // A wildcard loop over a literal range is a retry or iteration cap;
        // a loop that names its index walks data.
        if matches!(*expr.pat, syn::Pat::Wild(_))
            && let syn::Expr::Range(range) = &*expr.expr
            && range.end.as_deref().is_some_and(is_cap_literal)
        {
            let shape = format!("for _ in {}", compact(&range.to_token_stream().to_string()));
            self.inline_cap(shape, expr.for_token.span);
        }
        visit::visit_expr_for_loop(self, expr);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let method = call.method.to_string();
        if CREATION_METHODS.contains(&method.as_str())
            && call.args.len() == 1
            && !self.in_test()
            && self.file != ALLOCATE
        {
            self.scan.creations.push(Creation {
                file: self.file.clone(),
                scope: self.scope_key(),
                method: method.clone(),
                line: call.method.span().start().line,
            });
        }
        if CAP_CALLS.contains(&method.as_str()) && call.args.iter().any(is_cap_literal) {
            let shape = format!(
                ".{method}({})",
                compact(&call.args.to_token_stream().to_string())
            );
            self.inline_cap(shape, call.method.span());
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*call.func
            && let Some(last) = path.path.segments.last()
            && CAP_CALLS.contains(&last.ident.to_string().as_str())
            && call.args.iter().any(is_cap_literal)
        {
            let shape = format!(
                "{}({})",
                compact(&path.to_token_stream().to_string()),
                compact(&call.args.to_token_stream().to_string())
            );
            self.inline_cap(shape, last.ident.span());
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_struct(&mut self, expr: &'ast syn::ExprStruct) {
        for field in &expr.fields {
            if let syn::Member::Named(name) = &field.member
                && CAP_FIELDS.iter().any(|w| name.to_string().contains(w))
                && is_cap_literal(&field.expr)
            {
                let shape = format!(
                    "{name}: {}",
                    compact(&field.expr.to_token_stream().to_string())
                );
                self.inline_cap(shape, name.span());
            }
        }
        visit::visit_expr_struct(self, expr);
    }
}

/// Whether `attrs` hold a `cfg` that compiles the item only under test.
fn is_test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("cfg")
            && attr
                .parse_args::<syn::Meta>()
                .is_ok_and(|predicate| requires_test(&predicate))
    })
}

/// Whether a `cfg` predicate holds only under test: `test` itself, an
/// `all(..)` with such a term, or an `any(..)` whose every term is one.
fn requires_test(predicate: &syn::Meta) -> bool {
    match predicate {
        syn::Meta::Path(path) => path.is_ident("test"),
        syn::Meta::List(list) => {
            let Ok(terms) = list.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if list.path.is_ident("all") {
                terms.iter().any(requires_test)
            } else if list.path.is_ident("any") {
                !terms.is_empty() && terms.iter().all(requires_test)
            } else {
                false
            }
        }
        syn::Meta::NameValue(_) => false,
    }
}

fn path_attr(attrs: &[syn::Attribute]) -> Option<String> {
    attrs.iter().find_map(|attr| {
        let syn::Meta::NameValue(pair) = &attr.meta else {
            return None;
        };
        if !pair.path.is_ident("path") {
            return None;
        }
        match &pair.value {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(path),
                ..
            }) => Some(path.value()),
            _ => None,
        }
    })
}

fn type_name(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default(),
        other => compact(&other.to_token_stream().to_string()),
    }
}

fn is_limit_name(name: &str) -> bool {
    name.split('_')
        .any(|segment| LIMIT_WORDS.contains(&segment))
}

fn is_numeric(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .is_some_and(|s| NUMERIC_TYPES.contains(&s.ident.to_string().as_str())),
        syn::Type::Array(array) => is_numeric(&array.elem),
        syn::Type::Slice(slice) => is_numeric(&slice.elem),
        syn::Type::Reference(reference) => is_numeric(&reference.elem),
        _ => false,
    }
}

/// A literal of at least 2: smaller ones clamp to a unit range or keep a
/// value off zero, which bounds nothing.
fn is_cap_literal(expr: &syn::Expr) -> bool {
    let syn::Expr::Lit(syn::ExprLit { lit, .. }) = expr else {
        return false;
    };
    match lit {
        syn::Lit::Int(int) => int.base10_parse::<u128>().is_ok_and(|v| v >= 2),
        syn::Lit::Float(float) => float.base10_parse::<f64>().is_ok_and(|v| v >= 2.0),
        _ => false,
    }
}

/// An expression as its tokens print, compacted: how values are written in
/// the register and compared, so spacing and line breaks never matter.
fn tokens(expr: &syn::Expr) -> String {
    compact(&expr.to_token_stream().to_string())
}

/// Token-printer spacing undone where it reads badly in a shape.
fn compact(text: &str) -> String {
    text.replace(" . ", ".")
        .replace(" .. ", "..")
        .replace(" ..= ", "..=")
        .replace(" (", "(")
        .replace("( ", "(")
        .replace(" )", ")")
        .replace(" ,", ",")
        .replace(" :: ", "::")
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .expect("under the crate root")
        .to_string_lossy()
        .replace('\\', "/")
}

fn parse(path: &Path) -> syn::File {
    let source =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    syn::parse_file(&source).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// Scans `file` and every out-of-line module it declares. `mod_dir` is where
/// its `mod name;` children live.
fn walk_module(root: &Path, file: &Path, mod_dir: &Path, test_only: bool, scan: &mut Scan) {
    let ast = parse(file);
    let mut scanner = Scanner::new(relative(root, file), test_only, scan);
    scanner.visit_file(&ast);
    let children = std::mem::take(&mut scanner.children);
    for child in children {
        let dir = child
            .inline_mods
            .iter()
            .fold(mod_dir.to_path_buf(), |dir, m| dir.join(m));
        let (child_file, child_dir) = match child.path_attr {
            Some(path) => {
                let base = file.parent().expect("a source file has a directory");
                let child_file = child
                    .inline_mods
                    .iter()
                    .fold(base.to_path_buf(), |d, m| d.join(m))
                    .join(path);
                let stem = child_file
                    .file_stem()
                    .expect("a module file has a name")
                    .to_owned();
                let child_dir = child_file
                    .parent()
                    .expect("a module file has a directory")
                    .join(stem);
                (child_file, child_dir)
            }
            None => {
                let flat = dir.join(format!("{}.rs", child.name));
                if flat.is_file() {
                    (flat, dir.join(&child.name))
                } else {
                    (dir.join(&child.name).join("mod.rs"), dir.join(&child.name))
                }
            }
        };
        walk_module(root, &child_file, &child_dir, child.test_only, scan);
    }
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The crate's constants and inline caps, and the test names in `src/` and
/// `tests/`.
fn scan_crate(root: &Path) -> Scan {
    let mut scan = Scan::default();
    let src = root.join("src");
    walk_module(root, &src.join("lib.rs"), &src, false, &mut scan);
    let mut test_files = Vec::new();
    rust_files(&root.join("tests"), &mut test_files);
    for file in test_files {
        let ast = parse(&file);
        Scanner::new(relative(root, &file), true, &mut scan).visit_file(&ast);
    }
    scan
}

/// One `### \`key\`` section of the register.
#[derive(Debug)]
struct Entry {
    key: String,
    file: String,
    line: usize,
    fields: BTreeMap<String, String>,
}

impl Entry {
    fn field(&self, name: &str) -> &str {
        self.fields.get(name).map_or("", String::as_str)
    }

    fn underived(&self) -> bool {
        self.field("Derived from").starts_with("none")
    }

    fn untested(&self) -> bool {
        self.field("Tested by") == "untested"
    }

    /// The test names `Tested by` lists, in backticks.
    fn tests(&self) -> Vec<&str> {
        self.field("Tested by")
            .split('`')
            .skip(1)
            .step_by(2)
            .collect()
    }
}

fn parse_register(text: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut current: Option<Entry> = None;
    let mut last_field: Option<String> = None;
    for (index, line) in text.lines().enumerate() {
        if let Some(heading) = line.strip_prefix("### ") {
            entries.extend(current.take());
            current = Some(Entry {
                key: heading.trim().trim_matches('`').to_owned(),
                file: String::new(),
                line: index + 1,
                fields: BTreeMap::new(),
            });
            last_field = None;
            continue;
        }
        if line.starts_with('#') {
            entries.extend(current.take());
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        let trimmed = line.trim();
        if entry.file.is_empty() && trimmed.starts_with('`') && trimmed.ends_with('`') {
            entry.file = trimmed.trim_matches('`').to_owned();
        } else if let Some(field) = line.strip_prefix("- **")
            && let Some((name, value)) = field.split_once(":**")
        {
            entry
                .fields
                .insert(name.to_owned(), value.trim().to_owned());
            last_field = Some(name.to_owned());
        } else if line.starts_with("  ")
            && let Some(name) = &last_field
            && let Some(value) = entry.fields.get_mut(name)
        {
            value.push(' ');
            value.push_str(trimmed);
        } else if trimmed.is_empty() {
            last_field = None;
        }
    }
    entries.extend(current);
    entries
}

/// `path | scope | shape  # why` rows: inline literals that are not limits.
fn parse_allowlist(text: &str) -> Result<BTreeSet<(String, String, String)>, String> {
    let mut rows = BTreeSet::new();
    for (index, line) in text.lines().enumerate() {
        let (row, reason) = line.split_once('#').unwrap_or((line, ""));
        if row.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = row.split('|').map(str::trim).collect();
        let [path, scope, shape] = parts[..] else {
            return Err(format!(
                "{LITERAL_ALLOWLIST}:{}: expected `path | scope | shape  # why`",
                index + 1
            ));
        };
        if reason.trim().is_empty() {
            return Err(format!(
                "{LITERAL_ALLOWLIST}:{}: `{shape}` has no reason after `#`",
                index + 1
            ));
        }
        rows.insert((path.to_owned(), scope.to_owned(), shape.to_owned()));
    }
    Ok(rows)
}

fn skeleton(constant: &Constant) -> String {
    format!(
        "### `{}`\n\n`{}`\n\n- **Value:** `{}`\n- **Unit:** \n- **Bounds:** \n\
         - **Derived from:** \n- **Past it:** \n- **Tested by:** `<a test that drives it past>`\n",
        constant.key, constant.file, constant.value
    )
}

/// Every way the register and the code disagree.
fn problems(
    scan: &Scan,
    entries: &[Entry],
    allowlist: &BTreeSet<(String, String, String)>,
) -> Vec<String> {
    let mut problems = Vec::new();

    let mut by_key: BTreeMap<(&str, &str), Vec<&Constant>> = BTreeMap::new();
    for constant in &scan.constants {
        by_key
            .entry((constant.file.as_str(), constant.key.as_str()))
            .or_default()
            .push(constant);
    }

    let mut registered = BTreeSet::new();
    for entry in entries {
        let at = format!("{REGISTER}:{} `{}`", entry.line, entry.key);
        if !registered.insert((entry.file.as_str(), entry.key.as_str())) {
            problems.push(format!("{at}: registered twice"));
        }
        for field in FIELDS {
            if entry.field(field).is_empty() {
                problems.push(format!("{at}: missing **{field}:**"));
            }
        }
        if let Some(unknown) = entry.fields.keys().find(|f| !FIELDS.contains(&f.as_str())) {
            problems.push(format!("{at}: unknown field **{unknown}:**"));
        }
        match by_key.get(&(entry.file.as_str(), entry.key.as_str())).map(Vec::as_slice) {
            None | Some([]) => problems.push(format!(
                "{at}: no constant `{}` in `{}` (renamed, moved or removed? update or delete the entry)",
                entry.key, entry.file
            )),
            Some([constant]) => {
                let written = entry.field("Value").trim_matches('`');
                match syn::parse_str::<syn::Expr>(written) {
                    Ok(expr) if tokens(&expr) == constant.value => {}
                    Ok(_) => problems.push(format!(
                        "{at}: the register says `{written}`, {}:{} says `{}`. A changed \
                         value needs its derivation revisited, not just its number",
                        constant.file, constant.line, constant.value
                    )),
                    Err(error) => {
                        problems.push(format!("{at}: **Value:** `{written}` is not an expression: {error}"));
                    }
                }
            }
            Some(several) => problems.push(format!(
                "{at}: {} constants share this key in `{}`; give them distinct scopes",
                several.len(),
                entry.file
            )),
        }
        if !entry.underived() {
            let derivation = entry.field("Derived from").to_lowercase();
            if let Some(phrase) = NOT_A_DERIVATION.iter().find(|p| derivation.contains(*p)) {
                problems.push(format!(
                    "{at}: \"{phrase}\" is not a derivation: say what the value is computed or \
                     measured from"
                ));
            }
        }
        if !entry.untested() {
            for test in entry.tests() {
                if !scan.tests.contains(test) {
                    problems.push(format!("{at}: no `#[test] fn {test}` in src/ or tests/"));
                }
            }
            if entry.tests().is_empty() {
                problems.push(format!(
                    "{at}: **Tested by:** names no test (`name`, or `untested`)"
                ));
            }
        }
    }

    for constant in scan.constants.iter().filter(|c| c.limit_shaped) {
        if !registered.contains(&(constant.file.as_str(), constant.key.as_str())) {
            problems.push(format!(
                "{}:{}: `{}` is a limit with no entry in {REGISTER}. Add:\n\n{}",
                constant.file,
                constant.line,
                constant.key,
                skeleton(constant)
            ));
        }
    }

    let underived = entries.iter().filter(|e| e.underived()).count();
    let untested = entries.iter().filter(|e| e.untested()).count();
    for (what, count, ceiling, name) in [
        (
            "underived",
            underived,
            UNDERIVED_CEILING,
            "UNDERIVED_CEILING",
        ),
        ("untested", untested, UNTESTED_CEILING, "UNTESTED_CEILING"),
    ] {
        if count > ceiling {
            problems.push(format!(
                "{count} {what} entries, over the ceiling of {ceiling}: a new limit arrives \
                 derived and tested"
            ));
        } else if count < ceiling {
            problems.push(format!(
                "{count} {what} entries, under the ceiling of {ceiling}: lower `{name}` in \
                 tests/limits_register.rs to {count}"
            ));
        }
    }

    let mut matched = BTreeSet::new();
    for cap in &scan.inline_caps {
        let key = (cap.file.clone(), cap.scope.clone(), cap.shape.clone());
        if allowlist.contains(&key) {
            matched.insert(key);
        } else {
            problems.push(format!(
                "{}:{}: inline cap `{}` in `{}`. Name it as a constant and register it, or, if \
                 it bounds nothing, add `{} | {} | {}  # why` to {LITERAL_ALLOWLIST}",
                cap.file, cap.line, cap.shape, cap.scope, cap.file, cap.scope, cap.shape
            ));
        }
    }
    for stale in allowlist.difference(&matched) {
        problems.push(format!(
            "{LITERAL_ALLOWLIST}: `{} | {} | {}` matches nothing; delete the row",
            stale.0, stale.1, stale.2
        ));
    }

    problems.extend(creation_problems(&scan.creations, UNCHECKED_CREATIONS));
    problems
}

/// Creations outside [`ALLOCATE`] that `unchecked` does not list, and entries
/// of `unchecked` no creation matches.
fn creation_problems(creations: &[Creation], unchecked: &[(&str, &str)]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut matched = BTreeSet::new();
    for creation in creations {
        let key = (creation.file.as_str(), creation.scope.as_str());
        if unchecked.contains(&key) {
            matched.insert(key);
        } else {
            problems.push(format!(
                "{}:{}: `{}` in `{}` creates a GPU resource outside {ALLOCATE}. Create it \
                 through `backend::allocate`, which holds its size against the device's limits",
                creation.file, creation.line, creation.method, creation.scope
            ));
        }
    }
    for &(file, scope) in unchecked {
        if !matched.contains(&(file, scope)) {
            problems.push(format!(
                "`UNCHECKED_CREATIONS` lists `{file}` `{scope}`, which creates nothing outside \
                 {ALLOCATE} now: delete the entry"
            ));
        }
    }
    problems
}

#[test]
fn limits_are_registered() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let scan = scan_crate(root);
    let register = fs::read_to_string(root.join(REGISTER)).expect("the limits register");
    let entries = parse_register(&register);
    let allowlist_text =
        fs::read_to_string(root.join(LITERAL_ALLOWLIST)).expect("the literal allowlist");
    let allowlist = parse_allowlist(&allowlist_text).unwrap_or_else(|e| panic!("{e}"));

    let problems = problems(&scan, &entries, &allowlist);
    assert!(
        problems.is_empty(),
        "{} limit problem(s):\n\n{}\n\nThe rule is CLAUDE.md's **Limits**: a limit names the \
         resource it bounds, in that resource's unit, and how its value was derived.",
        problems.len(),
        problems.join("\n\n")
    );
}

#[cfg(test)]
mod scanner {
    use super::*;

    fn scan_source(source: &str) -> Scan {
        let mut scan = Scan::default();
        let ast = syn::parse_file(source).expect("fixture parses");
        Scanner::new("src/fixture.rs".to_owned(), false, &mut scan).visit_file(&ast);
        scan
    }

    fn keys(scan: &Scan) -> Vec<(&str, &str, bool)> {
        scan.constants
            .iter()
            .map(|c| (c.key.as_str(), c.value.as_str(), c.limit_shaped))
            .collect()
    }

    #[test]
    fn constants_are_keyed_by_their_scope_in_the_file() {
        let scan = scan_source(
            "const MAX_ITEMS: usize = 1 << 4;
             struct Pool;
             impl Pool { const POOL_CAPACITY: usize = 8; }
             fn walk() { const DEPTH: u32 = 16; }
             mod inner { pub static RETRY_LIMIT: u8 = 3; }
             const BUDGET_LINE_COLOR: Color = Color::linear(1.0, 1.0, 1.0, 0.4);",
        );
        assert_eq!(
            keys(&scan),
            [
                ("MAX_ITEMS", "1 << 4", true),
                ("Pool::POOL_CAPACITY", "8", true),
                ("walk::DEPTH", "16", false),
                ("inner::RETRY_LIMIT", "3", true),
                (
                    "BUDGET_LINE_COLOR",
                    "Color::linear(1.0, 1.0, 1.0, 0.4)",
                    false
                ),
            ]
        );
    }

    #[test]
    fn test_code_is_skipped_but_its_test_names_are_kept() {
        let scan = scan_source(
            "#[cfg(test)]
             mod tests {
                 const MAX_PROBE: usize = 3;
                 #[test]
                 fn probes() { for _ in 0..8 {} }
             }
             #[cfg(all(test, feature = \"text\"))]
             const MAX_TEXT_PROBE: usize = 3;
             #[cfg(not(test))]
             const MAX_SHIPPED: usize = 3;
             #[cfg(any(test, feature = \"testing\"))]
             const MAX_HARNESS: usize = 3;",
        );
        assert_eq!(
            keys(&scan),
            [("MAX_SHIPPED", "3", true), ("MAX_HARNESS", "3", true)]
        );
        assert!(scan.inline_caps.is_empty());
        assert!(scan.tests.contains("probes"));
    }

    #[test]
    fn inline_caps_are_flagged_by_shape() {
        let scan = scan_source(
            "fn caps(n: usize, x: f32, it: std::vec::IntoIter<u8>) {
                 for _ in 0..16 {}
                 for i in 0..4 { let _ = i; }
                 let _ = n.min(4096);
                 let _ = x.min(1.0);
                 let _ = x.clamp(0.0, 1.0);
                 let _ = it.take(3);
                 let _ = std::cmp::max(n, 64);
                 let _ = Config { max_items: 64, max_z: 0.0, width: 640 };
             }",
        );
        let shapes: Vec<(&str, &str)> = scan
            .inline_caps
            .iter()
            .map(|c| (c.scope.as_str(), c.shape.as_str()))
            .collect();
        assert_eq!(
            shapes,
            [
                ("caps", "for _ in 0..16"),
                ("caps", ".min(4096)"),
                ("caps", ".take(3)"),
                ("caps", "std::cmp::max(n, 64)"),
                ("caps", "max_items: 64"),
            ]
        );
    }

    #[test]
    fn register_entries_parse_with_wrapped_fields() {
        let entries = parse_register(
            "# Limits\n\n## Area\n\n### `Pool::POOL_CAPACITY`\n\n`src/pool.rs`\n\n\
             - **Value:** `8`\n- **Unit:** count\n- **Bounds:** pooled targets\n\
             - **Derived from:** three targets a layer,\n  times the layers alive at once\n\
             - **Past it:** grows\n- **Tested by:** `pool_grows`, `pool_shrinks`\n\n## Next area\n",
        );
        let [entry] = entries.as_slice() else {
            panic!("one entry, got {entries:?}");
        };
        assert_eq!(entry.key, "Pool::POOL_CAPACITY");
        assert_eq!(entry.file, "src/pool.rs");
        assert_eq!(
            entry.field("Derived from"),
            "three targets a layer, times the layers alive at once"
        );
        assert_eq!(entry.tests(), ["pool_grows", "pool_shrinks"]);
        assert!(!entry.underived() && !entry.untested());
    }

    #[test]
    fn disagreements_are_each_reported() {
        let scan = scan_source(
            "const MAX_ITEMS: usize = 8;
             const MAX_NEW: usize = 2;
             fn f(n: usize) -> usize { n.min(64) }",
        );
        let entries = parse_register(
            "### `MAX_ITEMS`\n\n`src/fixture.rs`\n\n- **Value:** `16`\n- **Unit:** count\n\
             - **Bounds:** items\n- **Derived from:** sufficient for most needs\n\
             - **Past it:** dropped\n- **Tested by:** `no_such_test`\n",
        );
        let found = problems(&scan, &entries, &BTreeSet::new()).join("\n");
        for expected in [
            "the register says `16`",
            "\"sufficient\" is not a derivation",
            "no `#[test] fn no_such_test`",
            "`MAX_NEW` is a limit with no entry",
            "inline cap `.min(64)` in `f`",
        ] {
            assert!(
                found.contains(expected),
                "missing `{expected}` in:\n{found}"
            );
        }
    }

    /// A one-argument `create_texture`, `create_buffer` or
    /// `create_buffer_init` is a wgpu creation; same-named methods with other
    /// arities, test code and the allocate module itself are not.
    #[test]
    fn gpu_creations_outside_allocate_are_found_and_held_to_the_list() {
        let scan = scan_source(
            "struct Atlas;
             impl Atlas {
                 fn grow(&self, device: &wgpu::Device) {
                     let _ = device.create_texture(&desc);
                     let _ = device.create_buffer_init(&init);
                 }
             }
             fn layout(renderer: &mut TextRenderer) {
                 let _ = renderer.create_buffer(\"text\", 12.0, 16.0);
             }
             #[cfg(test)]
             mod tests { fn probe(device: &wgpu::Device) { device.create_buffer(&desc); } }",
        );
        let found: Vec<_> = scan
            .creations
            .iter()
            .map(|c| (c.scope.as_str(), c.method.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("Atlas::grow", "create_texture"),
                ("Atlas::grow", "create_buffer_init")
            ]
        );

        let listed = creation_problems(&scan.creations, &[("src/fixture.rs", "Atlas::grow")]);
        assert!(listed.is_empty(), "{listed:?}");

        let unlisted = creation_problems(&scan.creations, &[("src/fixture.rs", "gone")]).join("\n");
        for expected in [
            "`create_texture` in `Atlas::grow` creates a GPU resource outside",
            "lists `src/fixture.rs` `gone`, which creates nothing",
        ] {
            assert!(
                unlisted.contains(expected),
                "missing `{expected}` in:\n{unlisted}"
            );
        }

        let mut allocate = Scan::default();
        let ast =
            syn::parse_file("fn texture(device: &wgpu::Device) { device.create_texture(&desc); }")
                .expect("fixture parses");
        Scanner::new(ALLOCATE.to_owned(), false, &mut allocate).visit_file(&ast);
        assert!(
            allocate.creations.is_empty(),
            "the allocate module creates freely"
        );
    }
}
