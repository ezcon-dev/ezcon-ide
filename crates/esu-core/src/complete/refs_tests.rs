use super::{Rename, apply, rename, uses};
use crate::complete::Request;
use crate::files::{language, test_dir};
use crate::symbols::Index;
use std::collections::HashMap;

fn with<T>(files: &[(&str, &str)], f: impl FnOnce(&Request, &std::path::Path) -> T) -> T {
    let d = test_dir("refs");
    for (p, t) in files {
        std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
        std::fs::write(d.join(p), t.replace('│', "")).unwrap();
    }
    let index = Index::new(&d);
    index.scan();
    let (path, offset, text) = (d.join(files[0].0), files[0].1.find('│').unwrap(), files[0].1.replace('│', ""));
    f(&Request { index: &index, language: language(&path), path: &path, text: &text, offset, explicit: false }, &d)
}

/// Đổi tên thành `new`; trả về nội dung mới của từng file, theo đúng thứ tự.
fn renamed(files: &[(&str, &str)], new: &str) -> (Vec<String>, Rename) {
    with(files, |r, d| {
        let out = rename(r, &HashMap::new(), new).unwrap_or_else(|e| panic!("{}: {e}", files[0].1));
        (files.iter().map(|(p, t)| apply(&t.replace('│', ""), out.sure.get(&d.join(p)).map_or(&[][..], |v| v))).collect(), out)
    })
}

#[track_caller]
fn check(files: &[(&str, &str)], new: &str, want: &[&str]) {
    let (got, _) = renamed(files, new);
    for (g, w) in got.iter().zip(want) { assert_eq!(g, w) }
}

#[test]
fn locals_keep_to_their_scope() {
    check(&[("a.rs", "fn f(│x: i32) -> i32 {\n  let y = x;\n  let x = x + 1;\n  println!(\"{x}\");\n  x\n}\nfn g(x: u8) {}")], "n", &["fn f(n: i32) -> i32 {\n  let y = n;\n  let x = n + 1;\n  println!(\"{x}\");\n  x\n}\nfn g(x: u8) {}"]);
    check(&[("a.rs", "fn f(x: i32) {\n  let │z = x;\n  println!(\"{z} {{z}} z\", );\n  let s = S { z };\n}\nstruct S { z: i32 }")], "n", &["fn f(x: i32) {\n  let n = x;\n  println!(\"{n} {{z}} z\", );\n  let s = S { z: n };\n}\nstruct S { z: i32 }"]);
    check(&[("a.go", "package a\nfunc f(err error) {\n\ta, │err := g()\n\tif err != nil { return }\n\tif err := h(); err != nil { print(err) }\n\tprint(a, err)\n}")], "e", &["package a\nfunc f(e error) {\n\ta, e := g()\n\tif e != nil { return }\n\tif err := h(); err != nil { print(err) }\n\tprint(a, e)\n}"]);
    check(&[("a.py", "total = 1\ndef f(xs):\n    total = 0\n    for x in xs:\n        │total = total + x\n    return [total for total in xs]\nprint(total)\n")], "sum_", &["total = 1\ndef f(xs):\n    sum_ = 0\n    for x in xs:\n        sum_ = sum_ + x\n    return [total for total in xs]\nprint(total)\n"]);
    check(&[("a.ts", "function f(│a: number) {\n  const o = { a, b: a };\n  const g = (a: string) => a;\n  return o.a + inner();\n  function inner() { return a }\n}")], "n", &["function f(n: number) {\n  const o = { a: n, b: n };\n  const g = (a: string) => a;\n  return o.a + inner();\n  function inner() { return n }\n}"]);
    check(&[("a.php", "<?php\nfunction f($│id) { $x = \"a $id\"; return $id + $x; }\nfunction g($id) { return $id; }")], "key", &["<?php\nfunction f($key) { $x = \"a $key\"; return $key + $x; }\nfunction g($id) { return $id; }"]);
}

#[test]
fn functions_across_files() {
    check(&[
        ("src/api.ts", "export function │load(id: string) { return id }\nconst x = { load: 1 };\n// load\n"),
        ("src/a.ts", "import { load } from './api';\nload('load');\nconst o = { load };\n"),
        ("src/b.ts", "import { load as l } from './api';\nl('1');\n"),
        ("src/c.ts", "import * as api from './api';\napi.load('1');\n"),
        ("src/d.ts", "import { load } from 'lib';\nload();\nfunction q(load: number) { return load }\n"),
        ("src/index.ts", "export { load } from './api';\n"),
        ("src/e.ts", "import { load } from '.';\nload('2');\n"),
    ], "fetchIt", &[
        "export function fetchIt(id: string) { return id }\nconst x = { load: 1 };\n// load\n",
        "import { fetchIt } from './api';\nfetchIt('load');\nconst o = { load: fetchIt };\n",
        "import { fetchIt as l } from './api';\nl('1');\n",
        "import * as api from './api';\napi.fetchIt('1');\n",
        "import { load } from 'lib';\nload();\nfunction q(load: number) { return load }\n",
        "export { fetchIt } from './api';\n",
        "import { fetchIt } from '.';\nfetchIt('2');\n",
    ]);
    check(&[
        ("store/s.go", "package store\n\nfunc │Open(p string) error { return nil }\nfunc other() { Open(\"a\") }\n"),
        ("main.go", "package main\n\nimport \"m/store\"\n\nfunc Open() {}\nfunc main() { store.Open(\"b\"); Open() }\n"),
        ("go.mod", "module m\n"),
    ], "Start", &["package store\n\nfunc Start(p string) error { return nil }\nfunc other() { Start(\"a\") }\n", "package main\n\nimport \"m/store\"\n\nfunc Open() {}\nfunc main() { store.Start(\"b\"); Open() }\n"]);
    check(&[
        ("src/lib.rs", "pub mod a;\nmod b;\nfn run() { a::go(); }\n│"), ("src/a.rs", "pub fn go() {}"),
    ].map(|(p, t)| if p == "src/lib.rs" { (p, "pub mod a;\nmod b;\nfn run() { a::│go(); }\n") } else { (p, t) }), "walk", &["pub mod a;\nmod b;\nfn run() { a::walk(); }\n", "pub fn walk() {}"]);
    check(&[
        ("pkg/a.py", "def │make(size, color=1):\n    return size\n"),
        ("main.py", "from pkg.a import make\nfrom pkg import a\nmake(1, color=2)\na.make(3)\nclass C:\n    def make(self): return make(1)\nC().make()\n"),
    ], "build", &["def build(size, color=1):\n    return size\n", "from pkg.a import build\nfrom pkg import a\nbuild(1, color=2)\na.build(3)\nclass C:\n    def make(self): return build(1)\nC().make()\n"]);
    check(&[
        ("pkg/a.py", "def make(size, │color=1):\n    return color\n"),
        ("main.py", "from pkg.a import make\ncolor = 3\nmake(1, color=color)\nother(color=1)\n"),
    ], "tint", &["def make(size, tint=1):\n    return tint\n", "from pkg.a import make\ncolor = 3\nmake(1, tint=color)\nother(color=1)\n"]);
}

#[test]
fn members_follow_types() {
    let (got, r) = renamed(&[
        ("src/m.ts", "export interface User { │name: string; id: number }\nexport interface Post { name: string }\n"),
        ("src/a.ts", "import { User, Post } from './m';\nfunction f(u: User, p: Post) {\n  const { name } = u;\n  const v: User = { name, id: 1 };\n  return u.name + p.name + name + v.name;\n}\nfunction g(x: any) { return x.name }\n"),
    ], "title");
    assert_eq!(got[0], "export interface User { title: string; id: number }\nexport interface Post { name: string }\n");
    assert_eq!(got[1], "import { User, Post } from './m';\nfunction f(u: User, p: Post) {\n  const { title: name } = u;\n  const v: User = { title: name, id: 1 };\n  return u.title + p.name + name + v.title;\n}\nfunction g(x: any) { return x.name }\n");
    // `x: any`: không biết chắc, phải hỏi người dùng.
    assert_eq!(r.maybe.values().map(Vec::len).sum::<usize>(), 1);
    check(&[
        ("a.go", "package a\n\ntype User struct { │Name string }\ntype Post struct { Name string }\nfunc f(u *User, p Post) string {\n\tv := User{Name: \"x\"}\n\tq := []User{{Name: \"y\"}}\n\t_ = Post{Name: \"z\"}\n\t_ = q\n\treturn u.Name + p.Name + v.Name\n}\n"),
    ], "Title", &["package a\n\ntype User struct { Title string }\ntype Post struct { Name string }\nfunc f(u *User, p Post) string {\n\tv := User{Title: \"x\"}\n\tq := []User{{Title: \"y\"}}\n\t_ = Post{Name: \"z\"}\n\t_ = q\n\treturn u.Title + p.Name + v.Title\n}\n"]);
    check(&[
        ("src/lib.rs", "pub struct User { pub │name: String }\nstruct Post { name: String }\nimpl User { fn new(name: String) -> Self { Self { name } } fn show(&self) -> &str { &self.name } }\nfn f(p: Post, u: User) { let User { name } = u; drop(p.name); drop(name) }\n"),
    ], "title", &["pub struct User { pub title: String }\nstruct Post { name: String }\nimpl User { fn new(name: String) -> Self { Self { title: name } } fn show(&self) -> &str { &self.title } }\nfn f(p: Post, u: User) { let User { title: name } = u; drop(p.name); drop(name) }\n"]);
}

#[test]
fn overrides_move_together() {
    check(&[
        ("a/Shape.java", "package a;\npublic interface Shape { double │area(); }\n"),
        ("a/Box.java", "package a;\npublic class Box implements Shape { public double area() { return 1; } }\n"),
        ("a/Land.java", "package a;\npublic class Land { double area() { return 2; } }\n"),
        ("a/Use.java", "package a;\nclass Use { double f(Shape s, Box b, Land l) { return s.area() + b.area() + l.area(); } }\n"),
    ], "size", &[
        "package a;\npublic interface Shape { double size(); }\n",
        "package a;\npublic class Box implements Shape { public double size() { return 1; } }\n",
        "package a;\npublic class Land { double area() { return 2; } }\n",
        "package a;\nclass Use { double f(Shape s, Box b, Land l) { return s.size() + b.size() + l.area(); } }\n",
    ]);
    check(&[
        ("a.go", "package a\ntype Dog struct{}\nfunc (d Dog) │Speak() string { return \"\" }\ntype Animal interface { Speak() string }\ntype Tv struct{}\nfunc (t Tv) Speak(n int) {}\nfunc f(a Animal) { a.Speak() }\n"),
    ], "Say", &["package a\ntype Dog struct{}\nfunc (d Dog) Say() string { return \"\" }\ntype Animal interface { Say() string }\ntype Tv struct{}\nfunc (t Tv) Speak(n int) {}\nfunc f(a Animal) { a.Say() }\n"]);
    check(&[("src/lib.rs", "trait T { fn │go(&self); fn new() -> Self; }\nstruct A;\nstruct B;\nimpl T for A { fn go(&self) {} fn new() -> Self { A } }\nimpl B { fn go(&self) {} }\nfn f(a: A, b: B) { a.go(); b.go(); }\n")], "run",
        &["trait T { fn run(&self); fn new() -> Self; }\nstruct A;\nstruct B;\nimpl T for A { fn run(&self) {} fn new() -> Self { A } }\nimpl B { fn go(&self) {} }\nfn f(a: A, b: B) { a.run(); b.go(); }\n"]);
}

#[test]
fn classes_and_styles() {
    check(&[
        ("a/User.cs", "namespace A { public class │User { public string Name { get; set; } public User() {} } }\n"),
        ("a/P.cs", "using A;\nclass P { User u = new User { Name = \"a\" }; }\n"),
    ], "Person", &["namespace A { public class Person { public string Name { get; set; } public Person() {} } }\n", "using A;\nclass P { Person u = new Person { Name = \"a\" }; }\n"]);
    check(&[
        ("a.css", ".│btn { color: red }\n.btn-big { }\na.btn:hover { }\n"),
        ("a.tsx", "const btn = 1;\nexport const A = () => <b className=\"btn btn-big\">btn</b>;\n"),
    ], "button", &[".button { color: red }\n.btn-big { }\na.button:hover { }\n", "const btn = 1;\nexport const A = () => <b className=\"button btn-big\">btn</b>;\n"]);
}

#[test]
fn refuses_and_warns() {
    let e = |files: &[(&str, &str)], new: &str| with(files, |r, _| rename(r, &HashMap::new(), new).err().map(|e| e.to_string()));
    assert!(e(&[("a.ts", "const │a = 1;")], "1x").unwrap().contains("hợp lệ"));
    assert!(e(&[("a.ts", "const │a = 1;")], "class").unwrap().contains("từ khoá"));
    assert!(e(&[("a.ts", "const a = │1;")], "b").is_some());
    let (_, r) = renamed(&[("a.ts", "function f() { const │a = 1; const b = 2; return a + b }")], "b");
    assert!(r.clash.is_some());
    // Nội dung chưa lưu của file khác được dùng thay cho bản trên đĩa.
    with(&[("a.ts", "export const │a = 1;"), ("b.ts", "")], |r, d| {
        let open = HashMap::from([(d.join("b.ts"), "import { a } from './a';\na;".to_string())]);
        assert_eq!(uses(r, &open, None).unwrap().uses.len(), 3);
    });
}
