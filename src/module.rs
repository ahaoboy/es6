//! ES module compilation, dependency loading and evaluation.
//!
//! The engine compiles each module body into a function whose first argument
//! is the exports namespace. [`ModuleStore`] owns compiled module records and
//! evaluated namespaces, so static `import` declarations can resolve both
//! host modules (registered through `require()` / [`ModuleRegistry::register`])
//! and JavaScript modules defined through [`ModuleRegistry::define`] or
//! [`Context::define_module`].
//!
//! ```text
//! let modules = runtime.modules();
//! modules.define("fib", fib_source)?;
//! let answer: f64 = modules.eval_default("main", main_source)?;
//! ```

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use crate::api::{Ctx, Object};
use crate::bytecode::FunctionDef;
use crate::compiler;
use crate::parser;
use crate::runtime::{Context, Error, Realm, Result};
use crate::value::{Env, FromJs, JsResult, JsValue};

/// A parsed, compiled module body, shared by the module handle and the
/// dependency store.
pub(crate) struct CompiledModule {
    pub(crate) name: Rc<str>,
    pub(crate) source: Rc<str>,
    pub(crate) definition: Rc<FunctionDef>,
}

/// Realm-owned module graph: compiled definitions plus evaluated namespaces
/// (and host values registered through `Runtime::register_module`).
#[derive(Default)]
pub(crate) struct ModuleStore {
    definitions: HashMap<String, Rc<CompiledModule>>,
    values: HashMap<String, JsValue>,
}

impl ModuleStore {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub(crate) fn get_cached(&self, name: &str) -> Option<JsValue> {
        self.values.get(name).cloned()
    }

    pub(crate) fn cache(&mut self, name: &str, value: JsValue) {
        self.values.insert(name.to_owned(), value);
    }

    pub(crate) fn define(&mut self, name: &str, module: Rc<CompiledModule>) {
        self.definitions.insert(name.to_owned(), module);
        self.values.remove(name);
    }

    pub(crate) fn define_source(&mut self, name: &str, source: &str) -> Result<()> {
        let module = compile_module(name, source)?;
        self.define(name, module);
        Ok(())
    }

    pub(crate) fn definition(&self, name: &str) -> Option<Rc<CompiledModule>> {
        self.definitions.get(name).cloned()
    }
}

fn map_parse_error(error: parser::ParseError) -> Error {
    Error::syntax(error.message, error.offset, error.line, error.column)
}

fn map_compile_error(error: parser::ParseError) -> Error {
    if error.offset > 0 || error.line > 0 {
        Error::syntax(error.message, error.offset, error.line, error.column)
    } else {
        Error::message(error.to_string())
    }
}

fn compile_module(name: &str, source: &str) -> Result<Rc<CompiledModule>> {
    let mut program = parser::parse(source).map_err(map_parse_error)?;
    let definition = compiler::compile_module(&mut program).map_err(map_compile_error)?;
    Ok(Rc::new(CompiledModule {
        name: Rc::from(name),
        source: Rc::from(source),
        definition,
    }))
}

fn evaluate_body(
    realm: &mut Realm,
    module: &CompiledModule,
    exports: &crate::object::ObjRef,
) -> JsResult<()> {
    let function = realm.make_js_function(module.definition.clone(), Env::new(0, None), None);
    crate::vm::call_value(
        realm,
        function,
        JsValue::Undefined,
        &[JsValue::Object(exports.clone())],
    )?;
    Ok(())
}

fn js_error(realm: &Realm, value: JsValue, source: Option<&str>) -> Error {
    let message = crate::vm::display_error(realm, value.clone());
    let mut error = Error::from_value(value, message);
    if let Some(source) = source
        && let Some(offset) = crate::vm::take_error_offset()
    {
        let (line, column) = crate::runtime::line_column(source, offset);
        error = error.with_position(offset, line, column);
    }
    error
}

/// Load and evaluate a defined module by name, caching its namespace. A
/// placeholder is installed before running the body so cyclic imports observe
/// the partially initialized namespace instead of recursing forever.
pub(crate) fn load_module(realm: &mut Realm, name: &str) -> JsResult<Option<JsValue>> {
    if let Some(value) = realm.module_store.get_cached(name) {
        return Ok(Some(value));
    }
    let Some(module) = realm.module_store.definition(name) else {
        return Ok(None);
    };
    let exports = realm.object();
    realm
        .module_store
        .cache(name, JsValue::Object(exports.clone()));
    if let Err(error) = evaluate_body(realm, &module, &exports) {
        realm.module_store.values.remove(name);
        return Err(error);
    }
    Ok(Some(JsValue::Object(exports)))
}

/// Parse and compile `source` into the realm's module store.
pub(crate) fn define_module(realm: &mut Realm, name: &str, source: &str) -> Result<()> {
    realm.module_store.define_source(name, source)
}

/// A declared (parsed and compiled) ES module.
pub struct Module<'js> {
    ctx: Ctx<'js>,
    module: Rc<CompiledModule>,
}

impl<'js> Module<'js> {
    /// `JS_NewModuleDef` (quickjs.c:4415): parse and compile a module.
    pub fn declare(ctx: Ctx<'js>, name: &str, source: &str) -> Result<Self> {
        let module = compile_module(name, source)?;
        Ok(Self { ctx, module })
    }

    pub fn name(&self) -> &str {
        &self.module.name
    }

    pub fn context(&self) -> Ctx<'js> {
        self.ctx
    }

    /// `JS_EvaluateModule` (quickjs.c:39564): run the module body and return
    /// its exports namespace. Imports resolve against the realm's module
    /// store, evaluating JavaScript dependencies on demand.
    pub fn eval(&self) -> Result<Object<'js>> {
        let context = self.ctx.context;
        let mut realm = context.realm.borrow_mut();
        let exports = realm.object();
        evaluate_body(&mut realm, &self.module, &exports)
            .map_err(|value| js_error(&realm, value, Some(&self.module.source)))?;
        realm
            .drain_jobs()
            .map_err(|value| js_error(&realm, value, None))?;
        Ok(Object::from_raw(
            self.ctx,
            crate::object::Object::from_ref(exports),
        ))
    }

    /// Evaluate the module and convert its `default` export through
    /// [`FromJs`], returning the value directly to Rust.
    pub fn eval_default<T: FromJs>(&self) -> Result<T> {
        self.eval()?.get("default")
    }

    /// Evaluate the module and convert its namespace through [`FromJs`].
    pub fn eval_value<T: FromJs>(&self) -> Result<T> {
        let exports = self.eval()?;
        let value = JsValue::Object(exports.into_raw().into_ref());
        T::from_js(value).ok_or_else(|| Error::message("Unexpected JavaScript value type"))
    }
}

/// Convenient handle for assembling and evaluating a JavaScript module graph.
///
/// A registry cheaply clones the runtime [`Context`]; definitions are compiled
/// immediately and evaluated lazily when imported or requested. The same
/// registry can register host module values, define inline modules, evaluate
/// an entry module and extract exports without borrowing a [`Ctx`].
#[derive(Clone)]
pub struct ModuleRegistry {
    context: Context,
}

impl ModuleRegistry {
    pub(crate) fn from_context(context: Context) -> Self {
        Self { context }
    }

    /// Compile and register a JavaScript module under `name`.
    pub fn define(&self, name: &str, source: &str) -> Result<()> {
        let mut realm = self.context.realm.borrow_mut();
        define_module(&mut realm, name, source)
    }

    /// Compile and register several modules in one call.
    pub fn define_many<I, N, S>(&self, modules: I) -> Result<()>
    where
        I: IntoIterator<Item = (N, S)>,
        N: AsRef<str>,
        S: AsRef<str>,
    {
        for (name, source) in modules {
            self.define(name.as_ref(), source.as_ref())?;
        }
        Ok(())
    }

    /// Read a JavaScript module from `path` and register it under `name`.
    pub fn define_file(&self, name: &str, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path)
            .map_err(|error| Error::message(format!("failed to read {}: {error}", path.display())))?;
        self.define(name, &source)
    }

    /// Register a host value/object as a module, resolvable by `require()` and
    /// static imports.
    pub fn register(&self, name: &str, value: impl Into<JsValue>) {
        self.context
            .realm
            .borrow_mut()
            .module_store
            .cache(name, value.into());
    }

    /// Compile and evaluate a module source, returning its exports namespace.
    pub fn eval<'a>(&'a self, name: &str, source: &str) -> Result<Object<'a>> {
        Module::declare(Ctx::new(&self.context), name, source)?.eval()
    }

    /// Compile and evaluate a module source and extract its `default` export.
    pub fn eval_default<T: FromJs>(&self, name: &str, source: &str) -> Result<T> {
        self.eval(name, source)?.get("default")
    }

    /// Evaluate a previously defined module (or return its cached namespace).
    pub fn exports<'a>(&'a self, name: &str) -> Result<Object<'a>> {
        let mut realm = self.context.realm.borrow_mut();
        let value = match load_module(&mut realm, name) {
            Ok(Some(value)) => value,
            Ok(None) => {
                return Err(Error::message(format!("module '{name}' is not defined")));
            }
            Err(value) => return Err(js_error(&realm, value, None)),
        };
        realm
            .drain_jobs()
            .map_err(|value| js_error(&realm, value, None))?;
        let JsValue::Object(object_ref) = value else {
            return Err(Error::message("module namespace is not an object"));
        };
        drop(realm);
        Ok(Object::from_raw(
            Ctx::new(&self.context),
            crate::object::Object::from_ref(object_ref),
        ))
    }

    /// Evaluate a previously defined module and extract its `default` export.
    pub fn default_export<T: FromJs>(&self, name: &str) -> Result<T> {
        self.exports(name)?.get("default")
    }
}

    #[cfg(test)]
mod tests {
    use crate::runtime::Runtime;

    const FIB_MODULE: &str = r#"
        export default function fib(n) {
            return n <= 1 ? n : fib(n - 1) + fib(n - 2);
        }
    "#;

    const MAIN_SCRIPT: &str = r#"
        import fib from "fib";
        export default fib(10);
    "#;

    #[test]
    fn js_module_imports_and_exports_default() {
        let runtime = Runtime::new().expect("runtime");
        let modules = runtime.modules();
        modules.define("fib", FIB_MODULE).expect("define fib");
        let answer: f64 = modules.eval_default("main", MAIN_SCRIPT).expect("eval main");
        assert_eq!(answer, 55.0);
    }

    #[test]
    fn defined_module_can_be_loaded_by_name() {
        let runtime = Runtime::new().expect("runtime");
        let modules = runtime.modules();
        modules.define("fib", FIB_MODULE).expect("define fib");
        modules.define("main", MAIN_SCRIPT).expect("define main");
        let answer: f64 = modules.default_export("main").expect("default export");
        assert_eq!(answer, 55.0);
        // Evaluating again uses the cached module namespace.
        let answer: f64 = modules.default_export("main").expect("cached export");
        assert_eq!(answer, 55.0);
    }

    #[test]
    fn named_and_namespace_imports_work() {
        let runtime = Runtime::new().expect("runtime");
        let modules = runtime.modules();
        modules
            .define_many([
                ("math", "export const base = 40; export function add(a, b) { return a + b; }"),
                (
                    "main",
                    "import { base, add } from 'math'; import * as math from 'math'; export default add(base, math.base);",
                ),
            ])
            .expect("define modules");
        let answer: f64 = modules.default_export("main").expect("default export");
        assert_eq!(answer, 80.0);
    }
}
