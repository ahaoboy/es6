//! Class declaration compilation, mirroring `js_parse_class`
//! (quickjs.c:25571).

use super::*;

impl Compiler<'_> {
    pub(super) fn compile_class(&mut self, class_id: ClassId) -> Result<(), ParseError> {
        let class = self.class(class_id);
        if class.super_class.is_some() {
            // The prototype chain and parent constructor are wired at runtime.
        }
        let name = class
            .name
            .map(|name| self.text(name))
            .unwrap_or("<anonymous>")
            .to_owned();
        let mut constructor = None;
        let mut methods = Vec::new();
        let mut instance_fields = Vec::new();
        let mut static_fields = Vec::new();
        for element_id in self.list(class.elements) {
            let element = self.class_element(*element_id);
            if element.kind == ClassElementKind::Field {
                let field_name = static_property_name(self.ast, element.key)
                    .ok_or_else(|| self.error("Computed class fields are not supported"))?;
                if element.is_static {
                    static_fields.push((field_name, element.value));
                } else {
                    instance_fields.push((field_name, element.value));
                }
                continue;
            }
            let Some(function) = element.function else {
                continue;
            };
            let method_name = match element.key {
                PropertyName::Ident(value) | PropertyName::String(value) => {
                    self.text(value).to_owned()
                }
                PropertyName::Number(value) => value.to_string(),
                PropertyName::Computed(_) => {
                    return Err(self.error("Computed class method names are not supported"));
                }
            };
            let is_constructor = !element.is_static && method_name == "constructor";
            let compiled = self.compile_child_function(
                function,
                is_constructor,
                class.super_class.is_some(),
                false,
            )?;
            if is_constructor {
                constructor = Some(compiled);
            } else {
                methods.push(ClassMethod {
                    name: Rc::from(method_name.as_str()),
                    function: compiled,
                    is_static: element.is_static,
                    is_getter: element.kind == ClassElementKind::Getter,
                    is_setter: element.kind == ClassElementKind::Setter,
                });
            }
        }
        if constructor.is_none() {
            let mut code = Vec::new();
            if class.super_class.is_some() {
                code.push(Op::SuperCall(0));
            }
            code.push(Op::Undefined);
            code.push(Op::Return);
            let uses_callee = code.iter().any(|op| matches!(op, Op::SuperCall(_)));
            constructor = Some(Rc::new(FunctionDef {
                name: Rc::from(name.as_str()),
                positions: vec![class.span.start as u32; code.len()],
                code,
                constants: Vec::new(),
                prop_caches: Vec::new(),
                env_size: 0,
                use_env: false,
                own_env: false,
                length: 0,
                is_arrow: false,
                is_async: false,
                is_generator: false,
                strict: true,
                is_class_fields: false,
                simple_params: 0,
                source: self.source_name.clone(),
                name_atom: crate::string::JsString::from(name.as_str()),
                uses_callee,
            }));
        }
        let instance_init = self.compile_field_initializer(&instance_fields)?;
        let static_init = self.compile_field_initializer(&static_fields)?;
        let def = Rc::new(ClassDef {
            name: Rc::from(name.as_str()),
            constructor,
            methods,
            instance_init,
            static_init,
            has_super: class.super_class.is_some(),
        });
        if let Some(parent) = class.super_class {
            self.compile_expr(parent)?;
        } else {
            self.emit(Op::Undefined);
        }
        let index = self.add_constant(Constant::Class(def));
        self.emit(Op::CreateClass(index));
        Ok(())
    }

    pub(super) fn compile_field_initializer(
        &mut self,
        fields: &[(String, Option<ExprId>)],
    ) -> Result<Option<Rc<FunctionDef>>, ParseError> {
        if fields.is_empty() {
            return Ok(None);
        }
        let mut child = Compiler::new(
            self.ast,
            false,
            self.capture_frames(),
            self.source_name.clone(),
        );
        // Field initializers run in a synthetic function created for the
        // class; preserve the enclosing environment chain so nested closures
        // can still reach captured outer bindings.
        child.needs_chain = !child.captured_frames.is_empty();
        child.strict = self.strict;
        for (name, initializer) in fields {
            child.emit(Op::This);
            child.push_string(name);
            if let Some(initializer) = *initializer {
                child.compile_expr(initializer)?;
            } else {
                child.emit(Op::Undefined);
            }
            child.emit(Op::SetProp);
            child.emit(Op::Pop);
        }
        child.emit(Op::ReturnUndefined);
        Ok(Some(Rc::new(child.finish(
            "<class_fields>",
            0,
            false,
            false,
            false,
            true,
        ))))
    }
}
