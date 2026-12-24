//! Biến còn hiệu lực tại một vị trí: tham số, biến cục bộ, biến lặp.
use crate::symbols::{field, kids};
use tree_sitter::Node;

/// Kiểu của biến đến từ đâu.
#[derive(Clone, Debug, PartialEq)]
pub enum Of {
    Unknown,
    Type(String),
    Expr(String),
    /// Trường của một giá trị khác: `const { a } = b`.
    Prop(Box<Of>, String),
    /// Phần tử của danh sách, hoặc thứ nằm trong Option/Result.
    Elem(Box<Of>),
    Nth(Box<Of>, usize),
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub at: usize,
    pub of: Of,
    pub function: bool,
    /// Đầu của khối chứa nó.
    pub scope: usize,
}

struct Find<'a> {
    text: &'a str,
    fam: &'a str,
    offset: usize,
    out: Vec<Local>,
    scope: usize,
    /// Đang ở ngay trong thân lớp.
    class: bool,
    /// Tên Python/PHP khai `global` trong hàm đang xét.
    global: Vec<String>,
    /// Khai báo nằm sau con trỏ nhưng vẫn dùng được.
    ahead: bool,
    every: bool,
    root: usize,
    cache: Option<&'a Cache>,
}

/// Biến do từng câu lệnh đã đóng khai ra; một file hỏi nhiều lần thì khỏi đọc lại.
pub type Cache = std::cell::RefCell<std::collections::HashMap<usize, Vec<Local>>>;

/// Theo thứ tự xuất hiện: biến ở sau che biến cùng tên ở trước.
pub fn locals(root: Node, text: &str, fam: &str, offset: usize, cache: &Cache) -> Vec<Local> {
    let mut f = Find { text, fam, offset, out: vec![], scope: 0, class: false, global: vec![], ahead: false, every: false, root: root.id(), cache: Some(cache) };
    f.walk(root);
    f.out
}

/// Mọi biến khai báo trong file, bất kể phạm vi.
pub fn every(root: Node, text: &str, fam: &str) -> Vec<Local> {
    let mut f = Find { text, fam, offset: usize::MAX, out: vec![], scope: 0, class: false, global: vec![], ahead: false, every: true, root: root.id(), cache: None };
    f.walk(root);
    f.out
}

/// Chỗ khai báo thật của một biến. Trong Python, PHP, Ruby, Bash gán lại vẫn là biến cũ.
pub fn origin<'l>(all: &'l [Local], l: &'l Local, fam: &str) -> &'l Local {
    if !matches!(fam, "python" | "php" | "ruby" | "bash" | "lua") { return l }
    all.iter().find(|x| x.name == l.name && (x.scope == l.scope || fam == "bash")).unwrap_or(l)
}

/// Nút mở phạm vi riêng: ở ngoài nó thì không thấy biến bên trong.
fn scope(kind: &str) -> bool {
    matches!(kind, "block" | "statement_block" | "compound_statement" | "function_body" | "class_body" | "declaration_list" | "body_statement" | "lambda_literal" | "arrow_function" | "closure_expression" | "func_literal" | "lambda" | "lambda_expression"
        | "function_item" | "function_declaration" | "function_definition" | "method_declaration" | "method_definition" | "method" | "singleton_method" | "class_declaration" | "class_definition" | "class" | "impl_item" | "function_expression" | "anonymous_function" | "generator_function_declaration"
        | "for_statement" | "while_expression" | "loop_expression" | "if_statement" | "while_statement" | "switch_statement" | "expression_switch_statement" | "type_switch_statement" | "expression_case" | "type_case" | "default_case" | "communication_case" | "for_expression" | "for_in_statement" | "foreach_statement" | "enhanced_for_statement" | "for_range_loop" | "match_arm" | "if_expression" | "catch_clause" | "do_block" | "local_function_statement" | "constructor_declaration" | "statements")
}

impl Find<'_> {
    fn t(&self, n: Node) -> String {
        self.text.get(n.byte_range()).unwrap_or("").to_string()
    }

    fn typed(&self, n: Node) -> Option<Of> {
        field(n, "type").or_else(|| kids(n).into_iter().find(|k| matches!(k.kind(), "type_annotation" | "user_type" | "nullable_type"))).map(|t| Of::Type(self.t(t).trim_start_matches([':', ' ']).trim().to_string()))
    }

    fn expr(&self, n: Option<Node>) -> Of {
        n.map_or(Of::Unknown, |n| { let t = self.t(n); if t.len() > 2000 { Of::Unknown } else { Of::Expr(t) } })
    }

    fn put(&mut self, name: String, at: usize, of: Of, function: bool) {
        if !name.is_empty() && name != "_" && !self.global.contains(&name) { self.out.push(Local { name, at, of, function, scope: self.scope }) }
    }

    /// Nút này mở phạm vi riêng. Python, PHP, Ruby, Bash chỉ có phạm vi theo hàm.
    fn opens(&self, kind: &str) -> bool {
        if matches!(kind, "list_comprehension" | "set_comprehension" | "dictionary_comprehension" | "generator_expression") { return true }
        scope(kind) && !(matches!(self.fam, "python" | "php" | "ruby" | "bash") && !["function", "method", "class", "lambda"].iter().any(|w| kind.contains(w)) && kind != "body_statement")
    }

    fn walk(&mut self, n: Node) {
        // `let x = x + 1`: vế phải vẫn nói tới x cũ.
        let inside = !self.every && matches!(self.fam, "rust" | "go" | "swift" | "jvm") && matches!(n.kind(), "let_declaration" | "let_condition" | "short_var_declaration" | "property_declaration" | "for_expression" | "var_spec")
            && field(n, "value").or(field(n, "right")).is_some_and(|v| v.start_byte() < self.offset && self.offset <= v.end_byte());
        if !inside { self.declare(n) }
        let all = kids(n);
        if !self.every && n.id() != self.root {
            let at = self.offset;
            for k in all.iter().filter(|k| k.start_byte() >= at) { self.later(*k) }
        }
        for k in all {
            if k.start_byte() >= self.offset { break }
            let block = self.opens(k.kind());
            if block && !self.every && k.end_byte() < self.offset {
                // Hàm lồng khai báo trước đó vẫn gọi được.
                if n.id() != self.root && !self.class && !matches!(n.kind(), "declaration_list" | "class_body" | "field_declaration_list") { self.nested(k) }
                continue;
            }
            if !block {
                if k.child_count() == 0 { continue }
                let Some(cache) = self.cache.filter(|_| k.end_byte() < self.offset) else { self.walk(k); continue };
                if let Some(v) = cache.borrow().get(&k.id()) { self.out.extend(v.iter().cloned()); continue }
                let from = self.out.len();
                self.walk(k);
                let new = self.out[from..].to_vec();
                cache.borrow_mut().insert(k.id(), new);
                continue;
            }
            // Thân hàm Go cùng phạm vi với tham số.
            let same = matches!(k.kind(), "block" | "statement_block" | "function_body" | "compound_statement" | "body_statement") && field(n, "body").is_some_and(|b| b.id() == k.id());
            if n.id() != self.root && field(k, "name").is_some() && !k.kind().contains("class") && !k.kind().contains("method") && !self.class { self.nested(k) }
            let keep = (self.scope, self.class, self.global.len());
            let function = k.kind().contains("function") || matches!(k.kind(), "method" | "method_declaration" | "singleton_method");
            if function && !self.every {
                let at = self.scope;
                match self.fam {
                    // Hàm Python không thấy biến của thân lớp chứa nó.
                    "python" if self.class => self.out.retain(|l| l.scope != at),
                    "php" | "ruby" if k.kind() != "anonymous_function" && k.kind() != "arrow_function" => self.out.retain(|l| l.function),
                    _ => {}
                }
                if self.fam == "python" { self.globals(k) }
            }
            if !same { self.scope = k.start_byte() }
            self.class = k.kind().contains("class") || (self.class && !function);
            self.walk(k);
            (self.scope, self.class) = (keep.0, keep.1);
            self.global.truncate(keep.2);
        }
    }

    fn globals(&mut self, n: Node) {
        for k in kids(n) {
            if matches!(k.kind(), "global_statement" | "nonlocal_statement") { for x in kids(k) { if x.kind() == "identifier" { let t = self.t(x); self.global.push(t) } } }
            else if !matches!(k.kind(), "function_definition" | "class_definition" | "lambda") { self.globals(k) }
        }
    }

    /// Hàm và lớp khai báo bên trong một hàm khác.
    fn nested(&mut self, k: Node) {
        if matches!(k.kind(), "function_declaration" | "generator_function_declaration" | "function_definition" | "function_item" | "local_function_statement" | "class_declaration" | "class_definition") && let Some(x) = field(k, "name") {
            let t = self.t(x);
            self.put(t, x.start_byte(), Of::Unknown, true);
        }
    }

    /// Tên khai báo ở phía sau mà chỗ con trỏ vẫn dùng được.
    fn later(&mut self, k: Node) {
        self.ahead = true;
        match (self.fam, k.kind()) {
            ("js" | "rust" | "csharp" | "swift", "function_declaration" | "generator_function_declaration" | "function_item" | "local_function_statement" | "class_declaration") => self.nested(k),
            ("js", "lexical_declaration" | "variable_declaration") => for d in kids(k) { if d.kind() == "variable_declarator" { self.declare(d) } },
            // `[x.a for x in xs]`: x dùng trước khi khai báo.
            ("python", "for_in_clause") => self.declare(k),
            _ => {}
        }
        self.ahead = false;
    }

    fn bind(&mut self, p: Node, of: Of) {
        match p.kind() {
            "identifier" | "simple_identifier" | "variable_name" | "shorthand_property_identifier_pattern" | "shorthand_field_identifier" | "type_identifier" if p.start_byte() < self.offset || self.ahead => {
                let name = self.t(p);
                if self.fam == "rust" && name.starts_with(char::is_uppercase) { return }
                // Go: `a, err := …` dùng lại `err` đã có trong cùng khối.
                if self.fam == "go" && self.out.iter().any(|l| l.name == name && l.scope == self.scope && !l.function) { return }
                self.put(name, p.start_byte(), of, false);
            }
            "object_pattern" => for k in kids(p) {
                match k.kind() {
                    "shorthand_property_identifier_pattern" => { let n = self.t(k); self.bind(k, Of::Prop(Box::new(of.clone()), n)) }
                    "pair_pattern" => if let Some(v) = field(k, "value") { let key = field(k, "key").map(|x| self.t(x)).unwrap_or_default(); self.bind(v, Of::Prop(Box::new(of.clone()), key)) },
                    "object_assignment_pattern" => if let Some(l) = field(k, "left") { let n = self.t(l); self.bind(l, Of::Prop(Box::new(of.clone()), n)) },
                    "rest_pattern" => if let Some(x) = k.named_child(0) { self.bind(x, of.clone()) },
                    _ => {}
                }
            },
            "assignment_pattern" => if let Some(l) = field(p, "left") { self.bind(l, of) },
            "struct_pattern" => {
                let ty = field(p, "type").map_or(of, |t| Of::Type(self.t(t)));
                for k in kids(p).into_iter().filter(|k| k.kind() == "field_pattern") {
                    let n = k.named_child(0).map(|c| self.t(c)).unwrap_or_default();
                    let x = field(k, "pattern").or(k.named_child(0));
                    if let Some(x) = x { self.bind(x, Of::Prop(Box::new(ty.clone()), n)) }
                }
            }
            "tuple_struct_pattern" => for k in kids(p).into_iter().filter(|k| k.is_named()).skip(1) { self.bind(k, Of::Elem(Box::new(of.clone()))) },
            "tuple" | "list" | "array_pattern" | "tuple_pattern" | "list_pattern" | "slice_pattern" | "or_pattern" | "pattern_list" | "expression_list" | "multi_variable_declaration" | "left_assignment_list" => {
                let v: Vec<_> = kids(p).into_iter().filter(|k| k.is_named()).collect();
                let one = v.len() == 1 && p.kind() == "expression_list";
                for (i, k) in v.into_iter().enumerate() { self.bind(k, if one { of.clone() } else { Of::Nth(Box::new(of.clone()), i) }) }
            }
            "rest_pattern" | "list_splat_pattern" | "dictionary_splat_pattern" | "mut_pattern" | "ref_pattern" | "reference_pattern" | "captured_pattern" | "variable_declaration" | "pattern" | "remaining_field_pattern" => for k in kids(p).into_iter().filter(|k| k.is_named() && !k.kind().ends_with("type") && k.kind() != "mutable_specifier") {
                self.bind(k, of.clone());
            },
            "pointer_declarator" | "reference_declarator" | "array_declarator" | "function_declarator" | "init_declarator" | "parenthesized_declarator" => {
                let d = field(p, "declarator").or_else(|| p.named_child(p.named_child_count().saturating_sub(1) as u32));
                if let Some(d) = d { self.bind(d, of) }
            }
            _ => {}
        }
    }

    fn declare(&mut self, n: Node) {
        let (f, k) = (|x: &str| field(n, x), kids(n));
        let typed = self.typed(n);
        if matches!(n.kind(), "type_parameter" | "constrained_type_parameter" | "optional_type_parameter" | "const_parameter" | "type_parameter_declaration") && let Some(x) = f("name").or(f("left")).or_else(|| n.named_child(0)).filter(|x| x.child_count() == 0) {
            let t = self.t(x);
            if self.fam != "python" { self.put(t, x.start_byte(), Of::Unknown, false) }
            return;
        }
        match (self.fam, n.kind()) {
            ("go", "type_switch_statement") => if let Some(p) = f("alias") { self.bind(p, Of::Unknown) },
            ("go", "receive_statement") => if let Some(p) = f("left") { self.bind(p, Of::Unknown) },
            ("rust", "type_parameters") => for x in k { if x.kind() == "type_identifier" { let t = self.t(x); self.put(t, x.start_byte(), Of::Unknown, false) } },
            ("rust", "let_declaration" | "let_condition") => { let of = typed.unwrap_or_else(|| self.expr(f("value"))); if let Some(p) = f("pattern") { self.bind(p, of) } }
            ("rust", "parameter") => if let Some(p) = f("pattern") { self.bind(p, typed.unwrap_or(Of::Unknown)) },
            ("rust", "closure_expression") => {
                let elem = self.closure_of(n);
                for p in f("parameters").map(kids).unwrap_or_default() {
                    if p.kind() == "parameter" { continue }
                    self.bind(p, elem.clone());
                }
            }
            ("rust", "for_expression") => { let of = Of::Elem(Box::new(self.expr(f("value")))); if let Some(p) = f("pattern") { self.bind(p, of) } }
            ("rust", "match_arm") => {
                let of = n.parent().and_then(|b| b.parent()).map_or(Of::Unknown, |m| self.expr(field(m, "value")));
                if let Some(p) = f("pattern").and_then(|p| p.named_child(0).or(Some(p))) { self.bind(p, of) }
            }
            ("go", "short_var_declaration") => { let of = self.expr(f("right")); if let Some(p) = f("left") { self.bind(p, of) } }
            ("go", "range_clause") => {
                let of = Of::Elem(Box::new(self.expr(f("right"))));
                let v: Vec<_> = f("left").map(kids).unwrap_or_default().into_iter().filter(|k| k.is_named()).collect();
                for (i, x) in v.into_iter().enumerate() { self.bind(x, if i == 1 { of.clone() } else { Of::Unknown }) }
            }
            ("go", "parameter_declaration" | "variadic_parameter_declaration" | "var_spec" | "const_spec") => {
                let mut of = typed.unwrap_or_else(|| self.expr(f("value")));
                if let Of::Type(t) = &mut of && n.kind().starts_with("variadic") { t.insert_str(0, "[]") }
                let mut c = n.walk();
                for x in n.children_by_field_name("name", &mut c).collect::<Vec<_>>() { self.bind(x, of.clone()) }
            }
            ("js", "variable_declarator") => {
                let mut of = typed.unwrap_or_else(|| self.expr(f("value")));
                // `const [x, setX] = useState<User>(…)`: x mang kiểu trong ngoặc nhọn.
                if let Of::Expr(e) = &of && let Some(r) = e.trim_start_matches("React.").strip_prefix("useState") {
                    of = match r.strip_prefix('<').and_then(|r| r.rfind(">(").map(|i| &r[..i])) {
                        Some(t) => Of::Type(format!("[{t}]")),
                        None => Of::Type(String::new()),
                    };
                }
                if let Some(p) = f("name") { self.bind(p, of) }
            }
            ("js", "required_parameter" | "optional_parameter") => { let of = typed.unwrap_or_else(|| n.parent().and_then(|p| p.parent()).map_or(Of::Unknown, |p| self.closure_of(p))); if let Some(p) = f("pattern") { self.bind(p, of) } }
            ("js", "arrow_function") => {
                let of = self.closure_of(n);
                if let Some(p) = f("parameter") { self.bind(p, of.clone()) }
                for (i, p) in f("parameters").map(kids).unwrap_or_default().into_iter().filter(|k| k.is_named()).enumerate() { self.bind(p, if i == 0 { of.clone() } else { Of::Unknown }) }
            }
            ("js", "function_declaration" | "method_definition" | "function_expression") => for p in f("parameters").map(kids).unwrap_or_default() { self.bind(p, Of::Unknown) },
            ("js", "for_in_statement") => { let of = if k.iter().any(|x| self.t(*x) == "of") { Of::Elem(Box::new(self.expr(f("right")))) } else { Of::Type("string".into()) }; if let Some(p) = f("left") { self.bind(p, of) } }
            ("js", "catch_clause") => if let Some(p) = f("parameter") { self.bind(p, Of::Type("Error".into())) },
            ("python", "assignment" | "named_expression") => { let of = typed.unwrap_or_else(|| self.expr(f("right").or(f("value")))); if let Some(p) = f("left").or(f("name")) { self.bind(p, of) } }
            ("python", "typed_parameter") => if let Some(p) = n.named_child(0) { self.bind(p, typed.unwrap_or(Of::Unknown)) },
            ("python", "typed_default_parameter" | "default_parameter") => if let Some(p) = f("name") { let of = typed.unwrap_or_else(|| self.expr(f("value"))); self.bind(p, of) },
            ("python", "parameters" | "lambda_parameters") => for p in k { self.bind(p, Of::Unknown) },
            ("python", "for_statement" | "for_in_clause") => {
                let right = f("right").map(|r| self.t(r)).unwrap_or_default();
                match right.strip_prefix("enumerate(").and_then(|r| r.strip_suffix(')')) {
                    Some(r) => for (i, x) in f("left").map(kids).unwrap_or_default().into_iter().filter(|k| k.is_named()).enumerate() { self.bind(x, if i == 1 { Of::Elem(Box::new(Of::Expr(r.into()))) } else { Of::Type("int".into()) }) },
                    None => if let Some(p) = f("left") { self.bind(p, Of::Elem(Box::new(Of::Expr(right)))) },
                }
            }
            ("python", "as_pattern") => { let of = self.expr(n.named_child(0)); if let Some(p) = f("alias").and_then(|a| a.named_child(0).or(Some(a))) { self.bind(p, of) } }
            ("php", "assignment_expression") => { let of = self.expr(f("right")); if let Some(p) = f("left") { self.bind(p, of) } }
            ("php", "simple_parameter" | "property_promotion_parameter") => if let Some(p) = f("name") { self.bind(p, typed.unwrap_or(Of::Unknown)) },
            ("php", "foreach_statement") => {
                let v: Vec<_> = k.into_iter().filter(|k| k.is_named()).collect();
                let of = Of::Elem(Box::new(self.expr(v.first().copied())));
                if let Some(x) = v.get(1) { if x.kind() == "pair" { if let Some(p) = x.named_child(1) { self.bind(p, of) } } else { self.bind(*x, of) } }
            }
            ("php", "catch_clause") => if let Some(p) = f("name") { self.bind(p, typed.unwrap_or(Of::Unknown)) },
            ("jvm", "local_variable_declaration") => {
                let mut c = n.walk();
                for d in n.children_by_field_name("declarator", &mut c).collect::<Vec<_>>() {
                    let of = match &typed { Some(Of::Type(t)) if t != "var" => Of::Type(t.clone()), _ => self.expr(field(d, "value")) };
                    if let Some(p) = field(d, "name") { self.bind(p, of) }
                }
            }
            ("jvm", "formal_parameter" | "catch_formal_parameter" | "resource" | "spread_parameter") => if let Some(p) = f("name") { self.bind(p, typed.unwrap_or(Of::Unknown)) },
            ("jvm", "enhanced_for_statement") => {
                let of = match typed { Some(Of::Type(t)) if t != "var" => Of::Type(t), _ => Of::Elem(Box::new(self.expr(f("value")))) };
                if let Some(p) = f("name") { self.bind(p, of) }
            }
            ("jvm", "lambda_expression") => {
                let of = self.closure_of(n);
                if let Some(p) = f("parameters") { if p.kind() == "identifier" { self.bind(p, of) } else { for x in kids(p) { self.bind(x, of.clone()) } } }
            }
            ("jvm", "property_declaration") => {
                let value = k.iter().position(|x| x.kind() == "=").and_then(|i| k.get(i + 1)).copied();
                for v in k.iter().filter(|x| x.kind().ends_with("variable_declaration")) { let of = self.typed(*v).unwrap_or_else(|| self.expr(value)); self.bind(*v, of) }
            }
            ("jvm" | "swift", "parameter" | "class_parameter") => {
                // Swift: `for user: User` có hai tên, tên sau mới dùng trong thân hàm.
                let x = k.iter().filter(|x| x.kind() == "simple_identifier").next_back().copied();
                if let Some(x) = x { self.bind(x, typed.unwrap_or(Of::Unknown)) }
            }
            ("jvm", "for_statement") => if let Some(i) = k.iter().position(|x| x.kind() == "variable_declaration") {
                let of = Of::Elem(Box::new(self.expr(k.iter().skip(i + 1).find(|x| x.is_named()).copied())));
                self.bind(k[i], of);
            },
            ("jvm", "lambda_literal") => {
                let of = self.closure_of(n);
                match k.iter().find(|x| x.kind() == "lambda_parameters") {
                    Some(p) => for x in kids(*p) { self.bind(x, of.clone()) },
                    None => self.put("it".into(), n.start_byte(), of, false),
                }
            }
            ("swift", "property_declaration") => { let of = typed.unwrap_or_else(|| self.expr(f("value"))); if let Some(p) = f("name") { self.bind(p, of) } }
            ("swift", "if_statement" | "guard_statement" | "while_statement") => {
                let mut c = n.walk();
                let names: Vec<_> = n.children_by_field_name("bound_identifier", &mut c).collect();
                for x in names {
                    let after: Vec<_> = k.iter().skip_while(|y| y.start_byte() <= x.start_byte()).collect();
                    let of = match after.first() { Some(e) if e.kind() == "=" => self.expr(after.get(1).map(|x| **x)), _ => Of::Expr(self.t(x)) };
                    // `if let user` che chính nó, không suy vòng tròn.
                    if of != Of::Expr(self.t(x)) { self.bind(x, of) }
                }
            }
            ("swift", "for_statement") => { let of = Of::Elem(Box::new(self.expr(f("collection")))); if let Some(p) = f("item") { self.bind(p, of) } }
            ("c", "declaration" | "parameter_declaration" | "optional_parameter_declaration" | "for_range_loop") => {
                let mut c = n.walk();
                for d in n.children_by_field_name("declarator", &mut c).collect::<Vec<_>>() {
                    let of = match &typed {
                        Some(Of::Type(t)) if t == "auto" => if n.kind() == "for_range_loop" { Of::Elem(Box::new(self.expr(f("right")))) } else { self.expr(field(d, "value")) },
                        Some(t) => t.clone(),
                        None => Of::Unknown,
                    };
                    self.bind(d, of);
                }
            }
            ("csharp", "variable_declaration") => for d in k.iter().filter(|x| x.kind() == "variable_declarator") {
                let v = d.named_child(d.named_child_count().saturating_sub(1) as u32).filter(|v| Some(v.id()) != field(*d, "name").map(|x| x.id()));
                let of = match &typed { Some(Of::Type(t)) if t != "var" => Of::Type(t.clone()), _ => self.expr(v) };
                if let Some(p) = field(*d, "name") { self.bind(p, of) }
            },
            ("csharp", "parameter" | "declaration_pattern" | "catch_declaration") => if let Some(p) = f("name") { self.bind(p, typed.unwrap_or(Of::Unknown)) },
            ("csharp", "foreach_statement") => {
                let of = match typed { Some(Of::Type(t)) if t != "var" => Of::Type(t), _ => Of::Elem(Box::new(self.expr(f("right")))) };
                if let Some(p) = f("left") { self.bind(p, of) }
            }
            ("csharp", "lambda_expression") => { let of = self.closure_of(n); if let Some(p) = f("parameters") { let v: Vec<_> = if p.kind() == "parameter_list" { kids(p).into_iter().filter_map(|x| field(x, "name")).collect() } else { p.named_child(0).into_iter().chain([p]).take(1).collect() }; for x in v { self.bind(x, of.clone()) } } }
            ("ruby", "assignment") => { let of = self.expr(f("right")); if let Some(p) = f("left") { self.bind(p, of) } }
            ("ruby", "method_parameters" | "block_parameters") => for p in k { if let Some(x) = field(p, "name") { self.bind(x, Of::Unknown) } else { self.bind(p, Of::Unknown) } },
            ("lua", "assignment_statement") if n.parent().is_some_and(|p| p.kind() == "variable_declaration") => {
                let v = k.iter().find(|x| x.kind() == "expression_list").and_then(|v| v.named_child(0));
                let of = self.expr(v);
                for x in k.iter().filter(|x| x.kind() == "variable_list").flat_map(|x| kids(*x)) { self.bind(x, of.clone()) }
            }
            ("lua", "parameters" | "variable_list") if n.kind() == "parameters" || n.parent().is_some_and(|p| p.kind().starts_with("for")) => for p in k { self.bind(p, Of::Unknown) },
            ("bash", "variable_assignment" | "for_statement") => if let Some(p) = f("name").or(f("variable")) { { let t = self.t(p); self.put(t, p.start_byte(), Of::Unknown, false) } },
            _ => {}
        }
    }

    /// Tham số của hàm truyền vào `danh_sách.map(…)` là phần tử của danh sách.
    fn closure_of(&self, n: Node) -> Of {
        let mut call = n.parent();
        while let Some(c) = call && matches!(c.kind(), "arguments" | "argument_list" | "argument" | "value_arguments" | "value_argument" | "annotated_lambda" | "call_suffix") { call = c.parent() }
        let Some(c) = call else { return Of::Unknown };
        let Some(f) = field(c, "function").or(field(c, "name")).or_else(|| c.named_child(0)) else { return Of::Unknown };
        // Java để đối tượng và tên hàm ở hai trường riêng.
        let text = match field(c, "object") { Some(o) => format!("{}.{}", self.t(o), self.t(f)), None => self.t(f) };
        let Some((recv, name)) = text.rsplit_once('.') else { return Of::Unknown };
        let each = matches!(name, "map" | "forEach" | "filter" | "find" | "findIndex" | "findLast" | "some" | "every" | "flatMap" | "sort" | "for_each" | "filter_map" | "find_map" | "any" | "all" | "position" | "and_then" | "is_some_and" | "map_or" | "inspect" | "max_by_key" | "min_by_key" | "sort_by_key" | "retain" | "take_while" | "skip_while"
            | "anyMatch" | "allMatch" | "ifPresent" | "removeIf" | "sortedBy" | "associateBy" | "groupBy" | "firstOrNull" | "first" | "onEach" | "Select" | "Where" | "First" | "FirstOrDefault" | "Any" | "All" | "ForEach" | "OrderBy" | "OrderByDescending" | "GroupBy" | "ToDictionary" | "Single" | "SingleOrDefault" | "SelectMany" | "Count" | "Sum");
        let same = matches!(name, "let" | "also" | "then" | "takeIf");
        let recv = recv.trim_end_matches(['?', ' ', '\n']).to_string();
        if each { Of::Elem(Box::new(Of::Expr(recv))) } else if same { if name == "then" { Of::Elem(Box::new(Of::Expr(recv))) } else { Of::Expr(recv) } } else { Of::Unknown }
    }
}
