use super::check;
use crate::complete::Request;
use crate::files::{language, test_dir};
use crate::symbols::Index;
use std::collections::HashMap;

/// Lỗi trong file đầu tiên, dạng `dòng luật: lời báo`.
fn found(files: &[(&str, &str)]) -> Vec<String> {
    let d = test_dir("check");
    for (p, t) in files {
        std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
        std::fs::write(d.join(p), t).unwrap();
    }
    let index = Index::new(&d);
    index.scan();
    let path = d.join(files[0].0);
    let r = Request { index: &index, language: language(&path), path: &path, text: files[0].1, offset: 0, explicit: false };
    check(&r, &HashMap::new()).iter().map(|p| format!("{} {}: {}", p.line + 1, p.code, p.message)).collect()
}

#[track_caller]
fn wrong(files: &[(&str, &str)], want: &[&str]) {
    assert_eq!(found(files), want, "{}", files[0].1);
}

#[track_caller]
fn clean(files: &[(&str, &str)]) { wrong(files, &[]) }

#[test]
fn syntax() {
    wrong(&[("a.go", "package a\n\nfunc F() {\n\tprintln((1)\n}\n")], &["4 syntax: Dấu ( chưa được đóng"]);
    wrong(&[("a.ts", "export function f() {\n  return [1, 2;\n}\n")], &["2 syntax: Dấu [ chưa được đóng"]);
    wrong(&[("a.rs", "fn f() {\n    let x = 1;\n    drop(x));\n}\n")], &["3 syntax: Thừa dấu )"]);
    let v = found(&[("a.json", "{\n\"a\": 1,}\n")]);
    assert!(v.len() == 1 && v[0].starts_with("2 syntax: JSON sai cú pháp"), "{v:?}");
    clean(&[("tsconfig.json", "{ // chú thích\n\"a\": 1,}\n")]);
    clean(&[("a.json", "{\"a\": [1, 2]}\n")]);
}

#[cfg(unix)]
#[test]
fn shell_syntax_is_checked_but_never_run() {
    let flag = std::env::temp_dir().join(format!("esu-check-{}", std::process::id()));
    let _ = std::fs::remove_file(&flag);
    let text = format!("touch '{}'\nif true; then\n  echo x\n", flag.display());
    let v = found(&[("a.sh", &text)]);
    assert!(v.len() == 1 && v[0].contains("syntax: Bash"), "{v:?}");
    clean(&[("a.sh", &format!("touch '{}'\n[[ $a =~ ^x$ ]] && echo ${{b:-1}}\n", flag.display()))]);
    assert!(!flag.exists());
}

#[test]
fn unknown_names() {
    wrong(&[("a.go", "package a\n\nfunc F(n int) int { return m + n }\n")], &["3 name: Không tìm thấy m"]);
    wrong(&[("a.py", "def f(a):\n    return total + a\n")], &["2 name: Không tìm thấy total"]);
    wrong(&[("a.ts", "export function f(a: number) { return a + totl; }\n")], &["1 name: Không tìm thấy totl"]);
    // Có trong dự án nhưng chưa import thì nói rõ ở đâu.
    let v = found(&[("a.ts", "export const x = format(1);\n"), ("lib.ts", "export function format(n: number) { return String(n); }\n")]);
    assert!(v.len() == 1 && v[0].contains("lib.ts"), "{v:?}");
    clean(&[("a.go", "package a\n\nimport \"fmt\"\n\nfunc F[T any](xs ...T) (n int, err error) {\n\tfor i, x := range xs { fmt.Println(i, x); n++ }\n\tif v, ok := any(n).(int); ok { n = v }\n\treturn\n}\n")]);
    clean(&[("a.py", "import os\n\ndef f(*a, **k):\n    with open(os.devnull) as h, open('b') as (x, y):\n        print(h, x, y)\n    return [i for i in a if (j := i)] + [k, __name__, j]\n")]);
    clean(&[("a.tsx", "import { useState } from 'react';\nexport function A({ n = 1, ...rest }: { n?: number }) {\n  const [v, setV] = useState(n);\n  return <div {...rest} onClick={() => setV(v + 1)}>{window.name}</div>;\n}\n")]);
    clean(&[("a.rs", "use std::collections::HashMap;\npub fn f(m: &HashMap<String, u8>) -> usize { let n = m.len(); m.iter().filter(|(k, v)| k.len() > n && **v > 1).count() }\n")]);
}

#[test]
fn broken_imports() {
    let v = found(&[("a.ts", "import { Usr } from './user';\nexport const x: Usr | null = null;\n"), ("user.ts", "export interface User { id: number }\n")]);
    assert!(v.len() == 1 && v[0].starts_with("1 import"), "{v:?}");
    let v = found(&[("a.ts", "import { User } from './usr';\nexport const x: User | null = null;\n"), ("user.ts", "export interface User { id: number }\n")]);
    assert!(v.len() == 1 && v[0].starts_with("1 import"), "{v:?}");
    clean(&[("a.ts", "import { User } from './user';\nimport css from './a.css';\nimport { z } from 'zod';\nexport const x: User | null = z(css);\n"), ("user.ts", "export * from './deep';\n"), ("deep.ts", "export interface User { id: number }\n"), ("a.css", ".a{}\n")]);
}

#[test]
fn unused_code() {
    wrong(&[("a.go", "package a\n\nimport \"os\"\n\nfunc F() int { return 1 }\n")], &["3 unused: os được import nhưng không dùng"]);
    wrong(&[("a.go", "package a\n\nimport r \"math/rand/v2\"\n\nfunc F() int { return 1 }\n")], &["3 unused: r được import nhưng không dùng"]);
    clean(&[("a.go", "package a\n\nimport (\n\t_ \"embed\"\n\t\"math/rand/v2\"\n\t\"example.com/x-go\"\n)\n\nfunc F() int { return rand.Int() }\n")]);
    wrong(&[("a.py", "import os\nimport sys\n\nprint(sys.argv)\n")], &["1 unused: os được import nhưng không dùng"]);
    let v = found(&[("a.ts", "export function f() {\n  return 1;\n  console.log(2);\n}\n")]);
    assert!(v.len() == 1 && v[0].starts_with("3 unreachable"), "{v:?}");
    clean(&[("a.ts", "export function f() {\n  return g();\n  function g() { return 1; }\n}\n")]);
}

#[test]
fn wrong_argument_count() {
    wrong(&[("a.go", "package a\n\nfunc add(a, b int) int { return a + b }\n\nvar X = add(1)\n")], &["5 args: add cần 2 tham số, đang truyền 1"]);
    wrong(&[("a.ts", "import { add } from './lib';\nexport const x = add(1, 2, 3);\n"), ("lib.ts", "export function add(a: number, b = 1) { return a + b; }\n")], &["2 args: add cần 1-2 tham số, đang truyền 3"]);
    wrong(&[("a.py", "class A:\n    def go(self, a, b): return a + b\n    def run(self): return self.go(1)\n")], &["3 args: go cần 2 tham số, đang truyền 1"]);
    wrong(&[("a.rs", "struct A;\nimpl A { fn go(&self, n: u8) -> u8 { n } }\npub fn f(a: &A) -> u8 { a.go() }\n")], &["3 args: go cần 1 tham số, đang truyền 0"]);
    clean(&[("a.go", "package a\n\nfunc wait(c <-chan map[string]int, n ...int) {}\nfunc two() (int, int) { return 1, 2 }\nfunc add(a, b int) {}\n\nfunc F() { wait(nil); wait(nil, 1, 2); add(two()) }\n")]);
    clean(&[("a.py", "class A:\n    def go(\n        self, a, b=1\n    ): return a\n    @classmethod\n    def make(cls, a): return cls.make(a)\n    def run(self): return self.go(1) + self.go(1, 2)\n")]);
}

#[test]
fn unknown_members() {
    let v = found(&[("a.go", "package a\n\ntype User struct{ Name string }\n\nfunc F(u *User) string { return u.Nmae }\n")]);
    assert!(v.len() == 1 && v[0].starts_with("5 member"), "{v:?}");
    let v = found(&[("a.rs", "struct User { name: String }\nimpl User { fn go(&self) -> usize { self.nmae.len() } }\n")]);
    assert!(v.iter().any(|x| x.starts_with("2 member")), "{v:?}");
    // Kiểu nhúng, kiểu generic và bí danh trùng tên vẫn thấy đủ thành viên.
    clean(&[
        ("app/a.go", "package app\n\nimport \"m/store\"\n\ntype Table = store.Table[int]\ntype Server struct{ *store.Server }\n\nfunc F(t *Table, s *Server) int { s.Close(); return t.Get(1) }\n"),
        ("store/s.go", "package store\n\ntype Table[T any] struct{ v T }\n\nfunc (t *Table[T]) Get(i int) T { return t.v }\n\ntype Server struct{}\n\nfunc (s *Server) Close() {}\n"),
        ("go.mod", "module m\n"),
    ]);
}

#[test]
fn missing_fields_and_duties() {
    let v = found(&[("a.rs", "pub struct P { pub x: u8, pub y: u8 }\npub fn f() -> P { P { x: 1 } }\n")]);
    assert_eq!(v, ["2 fields: P còn thiếu trường y"]);
    clean(&[("a.rs", "#[derive(Default)]\npub struct P { pub x: u8, pub y: u8 }\npub fn f() -> P { P { x: 1, ..Default::default() } }\n")]);
    let v = found(&[("a.rs", "pub trait T { fn a(&self); fn b(&self) {} }\npub struct S;\nimpl T for S {}\n")]);
    assert!(v.len() == 1 && v[0].starts_with("3 duties"), "{v:?}");
}

#[test]
fn constants_and_await() {
    let v = found(&[("a.ts", "const n = 1;\nexport function f() { n = 2; return n; }\n")]);
    assert!(v.len() == 1 && v[0].starts_with("2 const"), "{v:?}");
    let v = found(&[("a.ts", "export function f(p: Promise<number>) { return await p; }\n")]);
    assert!(v.len() == 1 && v[0].starts_with("1 await"), "{v:?}");
    clean(&[("a.ts", "export async function f(p: Promise<number>) { let n = await p; n = 2; return n; }\n")]);
}
