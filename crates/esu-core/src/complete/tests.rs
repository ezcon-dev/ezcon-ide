use super::*;
use crate::files::test_dir;

/// Dựng dự án từ các file; `│` đánh dấu con trỏ trong file đầu tiên.
struct Lab(PathBuf, Index, String, usize);

fn lab(files: &[(&str, &str)]) -> Lab {
    let d = test_dir("complete");
    for (p, t) in files {
        std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
        std::fs::write(d.join(p), t.replace('│', "")).unwrap();
    }
    let i = Index::new(&d);
    i.scan();
    let at = files[0].1.find('│').unwrap();
    Lab(d.join(files[0].0), i, files[0].1.replace('│', ""), at)
}

impl Lab {
    fn run(&self, explicit: bool) -> Vec<Item> {
        complete(&Request { index: &self.1, language: crate::files::language(&self.0), path: &self.0, text: &self.2, offset: self.3, explicit })
    }
    fn define(&self) -> Vec<Place> {
        define(&Request { index: &self.1, language: crate::files::language(&self.0), path: &self.0, text: &self.2, offset: self.3, explicit: false })
    }
}

fn names(files: &[(&str, &str)]) -> Vec<String> {
    lab(files).run(true).into_iter().map(|i| i.name).collect()
}

/// Các tên này đứng đầu, đúng thứ tự bất kỳ.
fn first(files: &[(&str, &str)], want: &[&str]) {
    let v = names(files);
    let head = &v[..v.len().min(want.len())];
    for w in want { assert!(head.iter().any(|x| x == w), "{}: cần {w} trong {} mục đầu của {:?}", files[0].1, want.len(), &v[..v.len().min(12)]) }
}

/// Kết quả sau khi chọn mục có tên này.
fn accept(files: &[(&str, &str)], name: &str) -> String {
    let l = lab(files);
    let v = l.run(false);
    let i = v.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("thiếu {name} trong {:?}", v.iter().map(|i| &i.name).collect::<Vec<_>>()));
    let mut t = l.2.clone();
    t.replace_range(i.from..l.3, &i.insert);
    if let Some((r, s)) = &i.extra { assert!(r.end <= i.from); t.replace_range(r.clone(), s) }
    t
}

#[test]
fn ranks_by_match() {
    let s = |q, n| score(q, n).unwrap_or(-1);
    assert!(s("get", "get") > s("get", "getUser") && s("get", "getUser") > s("get", "Getter"));
    assert!(s("gubi", "getUserById") > 50 && s("gui", "getUserById") > 50 && s("ubi", "getUserById") > 40);
    assert!(s("getu", "getUser") > s("user", "getUser") && s("user", "getUser") > s("gtsr", "getUser"));
    assert_eq!(score("xyz", "getUser"), None);
    assert_eq!(score("ub", "stub"), None);
}

#[test]
fn members_follow_types() {
    let model = ("user.go", "package app\ntype Base struct { ID int }\ntype User struct { Base; Name string }\nfunc (u *User) Rename(n string) error { return nil }\ntype Repo struct { cache map[string]*User }\nfunc NewRepo() *Repo { return nil }\nfunc (r *Repo) Find(id int) (*User, error) { return nil, nil }\nfunc (r *Repo) All() []*User { return nil }\n");
    first(&[("a.go", "package app\nfunc x() {\n\tr := NewRepo()\n\tu, err := r.Find(1)\n\tu.│\n}\n"), model], &["Name", "Rename", "ID", "Base"]);
    first(&[("a.go", "package app\nfunc x(r *Repo) {\n\tfor _, u := range r.All() {\n\t\tu.│\n\t}\n}\n"), model], &["Name", "Rename", "ID", "Base"]);
    first(&[("a.go", "package app\nfunc x(r *Repo) {\n\tr.│\n}\n"), model], &["Find", "All", "cache"]);
    let api = ("api.ts", "export interface User { id: number; profile: Profile }\nexport interface Profile { avatar: string }\nexport class Api {\n  constructor(private http: Http) {}\n  async user(id: number): Promise<User> { return null }\n  users(): User[] { return [] }\n}\nexport const store = { user: null as User, open(): void {} }\nexport function useAuth() { const login = () => {}; return { login, api: new Api() } }\n");
    first(&[("a.ts", "import { Api } from './api'\nasync function f() {\n  const u = await new Api().user(1)\n  u.│\n}\n"), api], &["id", "profile"]);
    first(&[("a.ts", "import { Api } from './api'\nconst a = new Api()\na.users().map(x => x.profile.│)\n"), api], &["avatar"]);
    first(&[("a.ts", "import { store } from './api'\nstore.│\n"), api], &["user", "open"]);
    first(&[("a.ts", "import { useAuth } from './api'\nconst { api } = useAuth()\napi.│\n"), api], &["user", "users", "http"]);
    first(&[("a.ts", "import * as api from './api'\napi.│\n"), api], &["Api", "store", "useAuth", "User", "Profile"]);
    first(&[("a.tsx", "import { User } from './api'\nconst [u, setU] = useState<User | null>(null)\nu?.│\n"), api], &["id", "profile"]);
    first(&[("a.ts", "class A { name: string; go() { this.│ } }\n")], &["name", "go"]);
    first(&[("a.py", "from repo import Repo\nr = Repo()\nr.find(1).│\n"), ("repo.py", "class User:\n    name: str\n    def save(self): ...\nclass Repo:\n    def find(self, id) -> \"User\": ...\n")], &["name", "save"]);
    first(&[("a.py", "class S:\n    def __init__(self, db: Db):\n        self.db = db\n    def go(self):\n        self.db.│\nclass Db:\n    def query(self): ...\n")], &["query"]);
    first(&[("src/a.rs", "use crate::b::Repo;\nfn f(r: &Repo) {\n    let u = r.find(1).unwrap();\n    u.│\n}\n"), ("src/b.rs", "pub struct User { pub name: String }\nimpl User { pub fn save(&self) {} }\npub struct Repo;\nimpl Repo { pub fn find(&self, id: u8) -> Option<User> { None } }\n"), ("Cargo.toml", "[package]\nname = \"x\"\n")], &["name", "save"]);
    first(&[("src/a.rs", "fn f() { crate::b::│ }\n"), ("src/b.rs", "pub struct Repo;\npub fn open() {}\n"), ("Cargo.toml", "[package]\nname = \"x\"\n")], &["Repo", "open"]);
    first(&[("A.java", "class A { private Repo repo; void f() { repo.find(1).│ } }\n"), ("Repo.java", "public class Repo { User find(int id) { return null; } }\nclass User extends Base { String name; void save() {} }\nclass Base { int id; }\n")], &["name", "save", "id"]);
    first(&[("a.php", "<?php\nclass A { public function __construct(private Repo $repo) {} function f() {\n$u = $this->repo->find(1);\n$u->│\n} }\n"), ("Repo.php", "<?php\nclass Repo { function find($id): ?User {} }\nclass User { public string $name; function save() {} }\n")], &["name", "save"]);
    first(&[("a.kt", "class A(private val repo: Repo) {\n  fun f() {\n    val u = repo.find(1)\n    u?.│\n  }\n}\n"), ("r.kt", "class Repo {\n  fun find(id: Int): User? = null\n}\ndata class User(val name: String) {\n  fun save() {}\n}\n")], &["name", "save"]);
    first(&[("a.swift", "func f(r: Repo) {\n  let u = r.find()\n  u.│\n}\n"), ("r.swift", "class Repo { func find() -> User { } }\nstruct User { var name: String\n func save() {} }\n")], &["name", "save"]);
    first(&[("a.cs", "class A { Repo repo; void F() { var u = repo.Find(1); u.│ } }\n"), ("r.cs", "public class Repo { public User Find(int id) { return null; } }\npublic class User { public string Name { get; set; } public void Save() {} }\n")], &["Name", "Save"]);
    first(&[("a.cpp", "#include \"r.h\"\nvoid f() { Repo r; auto u = r.find(1); u->│ }\n"), ("r.h", "class User { public: int name; void save(); };\nclass Repo { public: User* find(int id); };\n")], &["name", "save"]);
    first(&[("a.dart", "void f(Repo repo) {\n  final u = repo.find(1);\n  u.│\n}\n"), ("r.dart", "class Repo {\n  User find(int id) => User();\n}\nclass User {\n  String name = '';\n  void save() {}\n}\n")], &["name", "save"]);
    first(&[("a.rb", "class A\n  attr_accessor :name\n  def go\n    self.│\n  end\nend\n")], &["name", "go"]);
    first(&[("a.lua", "local M = {}\nfunction M.open(a) end\nfunction M.stop() end\nM.│\n")], &["open", "stop"]);
    first(&[("q.sql", "SELECT u.│ FROM users u;\n"), ("s.sql", "CREATE TABLE users (id INT, name TEXT);\n")], &["id", "name"]);
    // Kiểu có sẵn.
    first(&[("a.ts", "const s = 'x'\ns.toU│\n")], &["toUpperCase"]);
    first(&[("a.ts", "const s = 'a,b'.split(',')\ns.fil│\n")], &["fill", "filter"]);
}

#[test]
fn members_after_bare_dot() {
    // Chưa gõ chữ nào sau dấu chấm, dòng dưới còn code.
    first(&[("a.ts", "interface U { id: number }\nfunction f(u: U) {\n  u.│\n  return 1\n}\n")], &["id"]);
    first(&[("a.go", "package p\ntype U struct { ID int }\nfunc f(u U) {\n\tu.│\n\tprintln(1)\n}\n")], &["ID"]);
    first(&[("a.py", "class U:\n    id = 1\ndef f(u: U):\n    u.│\n    return 1\n")], &["id"]);
}

#[test]
fn project_symbols_bring_imports() {
    assert_eq!(accept(&[("src/a.ts", "const x = fetchU│\n"), ("src/lib/api.ts", "export function fetchUser(id: string) {}\n")], "fetchUser"), "import { fetchUser } from './lib/api';\n\nconst x = fetchUser\n");
    let alias = ("tsconfig.json", "{\"compilerOptions\":{\"paths\":{\"@/*\":[\"./src/*\"]}}}");
    assert_eq!(accept(&[("src/p/q/a.tsx", "const x = <Butt│\n"), ("src/ui/Button.tsx", "export default function Button() {}\n"), alias, ("package.json", "{}")], "Button"), "import Button from '@/ui/Button';\n\nconst x = <Button\n");
    assert_eq!(accept(&[("cmd/main.go", "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tNewSt│\n}\n"), ("store/s.go", "package store\nfunc NewStore() {}\n"), ("go.mod", "module x.io/app\n")], "NewStore"), "package main\n\nimport \"fmt\"\nimport \"x.io/app/store\"\n\nfunc main() {\n\tstore.NewStore\n}\n");
    assert_eq!(accept(&[("app/a.py", "import os\n\nmake_us│\n"), ("app/svc/users.py", "def make_user(): ...\n"), ("pyproject.toml", "")], "make_user"), "import os\nfrom app.svc.users import make_user\n\nmake_user\n");
    assert_eq!(accept(&[("src/main.rs", "mod b;\nfn main() { open_st│ }\n"), ("src/b.rs", "pub fn open_store() {}\n"), ("Cargo.toml", "name = \"x\"")], "open_store"), "use crate::b::open_store;\n\nmod b;\nfn main() { open_store }\n");
    assert_eq!(accept(&[("A.php", "<?php\nnamespace App;\n\nclass A { function f() { new UserSe│ } }\n"), ("S.php", "<?php\nnamespace App\\Svc;\nclass UserService {}\n")], "UserService"), "<?php\nnamespace App;\n\nuse App\\Svc\\UserService;\n\nclass A { function f() { new UserService } }\n");
    assert_eq!(accept(&[("lib/a.dart", "void f() { UserPa│ }\n"), ("lib/x/user.dart", "class UserPage {}\n"), ("pubspec.yaml", "name: shop\n")], "UserPage"), "import 'package:shop/x/user.dart';\n\nvoid f() { UserPage }\n");
    // Thư viện đã dùng ở file khác.
    assert_eq!(accept(&[("a.tsx", "const x = useSt│\n"), ("b.tsx", "import { useState } from 'react'\n")], "useState"), "import { useState } from 'react';\n\nconst x = useState\n");
    assert_eq!(accept(&[("A.java", "package a;\n\nclass A { Lis│ }\n"), ("B.java", "package a;\nimport java.util.ListIterator;\nclass B {}\n")], "ListIterator"), "package a;\n\nimport java.util.ListIterator;\n\nclass A { ListIterator }\n");
}

#[test]
fn glob_imports_are_enough() {
    let l = lab(&[("src/a.rs", "use crate::b::*;\nfn f() { open_st│ }\n"), ("src/b.rs", "pub fn open_store() {}\n"), ("Cargo.toml", "name = \"x\"")]);
    let v = l.run(false);
    assert!(v[0].name == "open_store" && v[0].extra.is_none(), "{v:?}");
}

#[test]
fn locals_first_and_quiet_places() {
    first(&[("a.ts", "const userAll = 1\nfunction f(userId: string) {\n  const userName = ''\n  use│\n}\n")], &["userId", "userName"]);
    first(&[("a.py", "def f(user_id):\n    for user in []:\n        us│\n")], &["user", "user_id"]);
    first(&[("a.rs", "fn f(value: u8) {\n    if let Some(valid) = x { va│ }\n}\n")], &["value", "valid"]);
    assert!(names(&[("a.ts", "// use│\nconst useful = 1\n")]).is_empty());
    assert!(names(&[("a.ts", "const useful = 1\nconst s = 'use│'\n")]).is_empty());
    assert!(names(&[("a.py", "x = 1 # use│\n")]).is_empty());
    let l = lab(&[("a.ts", "const useful = 1\nconst use│\n")]);
    assert!(l.run(false).is_empty());
    // Trong `${…}` vẫn là code.
    first(&[("a.ts", "const useful = 1\nconst s = `a ${usef│}`\n")], &["useful"]);
}

#[test]
fn strings_and_tags() {
    let css = ("a.css", ".btn-primary { color: red }\n.btn { }\n");
    first(&[("a.tsx", "const x = <a className=\"btn-p│\" />\n"), css], &["btn-primary"]);
    first(&[("a.html", "<a class=\"x bt│\">\n"), css], &["btn", "btn-primary"]);
    first(&[("src/a.ts", "import x from './│'\n"), ("src/lib/api.ts", ""), ("src/b.ts", "")], &["lib", "b"]);
    first(&[("src/a.ts", "import x from './lib/│'\n"), ("src/lib/api.ts", "")], &["api"]);
    first(&[("a.tsx", "import { Card } from './card'\nconst x = <Card ti│ />\n"), ("card.tsx", "interface Props { title: string; tint: string }\nexport function Card({ title, tint }: Props) {}\n")], &["title", "tint"]);
    first(&[("a.css", ":root { --main: red }\na { color: var(--m│) }\n")], &["--main"]);
    first(&[("a.css", "a { backgr│ }\n")], &["background"]);
    first(&[("Makefile", "build:\n\techo\nall: bui│\n")], &["build"]);
    first(&[("a.sh", "deploy_app() { :; }\ndep│\n")], &["deploy_app"]);
    first(&[("a.yaml", "services:\n  database: 1\ndata│\n")], &["database"]);
}

#[test]
fn finds_definitions() {
    let l = lab(&[("a.ts", "import { Api } from './api'\nconst a = new Api()\na.us│er()\n"), ("api.ts", "export class Api {\n  user() {}\n}\nclass Other { user() {} }\n")]);
    let d = l.define();
    assert_eq!((d.len(), d[0].line, d[0].col, d[0].path.ends_with("api.ts")), (1, 1, 2, true));
    let l = lab(&[("a.go", "package a\nfunc f(name string) { println(na│me) }\n")]);
    assert_eq!((l.define()[0].line, l.define()[0].col), (1, 7));
    let l = lab(&[("a.ts", "import x from './l│ib/b'\n"), ("lib/b.ts", "export default 1")]);
    assert!(l.define()[0].path.ends_with("lib/b.ts"));
    let l = lab(&[("a.py", "from b import make\nma│ke()\n"), ("b.py", "# Tạo mới\ndef make(a, b=1):\n    pass\n")]);
    let h = hover(&Request { index: &l.1, language: "python", path: &l.0, text: &l.2, offset: l.3, explicit: false }).unwrap();
    assert!(h.contains("make(a, b=1)") && h.contains("Tạo mới") && h.contains("b.py:2"), "{h}");
}
