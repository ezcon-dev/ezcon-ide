//! Biểu tượng theo loại file. Chỉ xét tên, không mở file, nên vẽ danh sách dài vẫn nhẹ.
//! Ngôn ngữ lập trình dùng ký hiệu chữ có màu; không dùng logo của bên nào.
use crate::ui::{mono, MUT, icon, tint};
use gpui_kit::assets::IconName as I;
use gpui_kit::*;
use std::path::Path;

#[derive(Clone, Copy)]
enum Look {
    Text(&'static str),
    Glyph(I),
}
use Look::{Glyph as G, Text as T};

const BLUE: u32 = 0x6cb2f7;
const CYAN: u32 = 0x5fd3e0;
const GREEN: u32 = 0x86d08a;
const YELLOW: u32 = 0xf0cf5a;
const ORANGE: u32 = 0xf39a5b;
const RED: u32 = 0xf2837b;
const PINK: u32 = 0xef8fc4;
const PURPLE: u32 = 0xb79af5;

/// Tên file có nghĩa riêng, xét trước phần đuôi.
fn by_name(n: &str) -> Option<(Look, u32)> {
    let starts = |all: &[&str]| all.iter().any(|p| n.starts_with(p));
    Some(match n {
        "package.json" | "package-lock.json" | "npm-shrinkwrap.json" | "yarn.lock" | "pnpm-lock.yaml" | "pnpm-workspace.yaml" | "bun.lock" | "bun.lockb" | ".npmrc" | ".nvmrc" => (G(I::Package), RED),
        "cargo.toml" | "cargo.lock" | "lakefile.lean" | "lake-manifest.json" | "rust-toolchain.toml" | "rust-toolchain" => (G(I::Package), ORANGE),
        "go.mod" | "go.sum" | "go.work" => (G(I::Package), CYAN),
        "pyproject.toml" | "poetry.lock" | "uv.lock" | "pipfile" | "pipfile.lock" | "setup.py" | "setup.cfg" => (G(I::Package), BLUE),
        "gemfile" | "gemfile.lock" | "podfile" | "podfile.lock" | "composer.json" | "composer.lock" | "pubspec.yaml" | "pubspec.lock" | "package.swift" | "package.resolved" | "pom.xml" | "cartfile" | "brewfile" | "mix.exs" | "mix.lock" | "deno.json" | "deno.lock" | "nuget.config" | "conanfile.txt" | "vcpkg.json" | "flake.lock" | "libs.versions.toml" => (G(I::Package), PURPLE),
        ".gitignore" | ".gitattributes" | ".gitmodules" | ".gitkeep" | ".mailmap" | ".git-blame-ignore-revs" | ".gitlab-ci.yml" => (G(I::GitBranch), ORANGE),
        "makefile" | "gnumakefile" | "cmakelists.txt" | "justfile" | "rakefile" | "build.gradle" | "build.gradle.kts" | "gradlew" | "gradlew.bat" | "mvnw" | "build.zig" | "build.rs" | "meson.build" | "sconstruct" | "build" | "build.bazel" | "workspace" | "taskfile.yml" | "taskfile.yaml" | "procfile" | "fastfile" | "appfile" | "jenkinsfile" => (G(I::Hammer), ORANGE),
        "claude.md" | "claude.local.md" | "agents.md" | "gemini.md" | "skill.md" | "memory.md" | ".mcp.json" | ".cursorrules" | "copilot-instructions.md" => (G(I::Bot), ORANGE),
        "tsconfig.json" | "jsconfig.json" | ".editorconfig" | ".babelrc" | ".browserslistrc" | ".tool-versions" | ".python-version" | ".node-version" | ".ruby-version" | "turbo.json" | "nx.json" | "lerna.json" | "biome.json" | "vercel.json" | "netlify.toml" | "firebase.json" | ".firebaserc" | "app.json" | "eas.json" | "angular.json" | "components.json" | "manifest.json" | "analysis_options.yaml" | "rustfmt.toml" | ".rustfmt.toml" | "clippy.toml" | ".clang-format" | ".clang-tidy" | ".clangd" | ".flake8" | ".pylintrc" | "mypy.ini" | "ruff.toml" | ".metadata" | ".swiftlint.yml" | ".htaccess" | ".ds_store" => (G(I::Settings), BLUE),
        "authorized_keys" | "known_hosts" | "id_rsa" | "id_ed25519" | ".netrc" => (G(I::KeyRound), YELLOW),
        "robots.txt" | "sitemap.xml" | "favicon.ico" | "cname" | "humans.txt" => (G(I::Globe), CYAN),
        "nginx.conf" | "caddyfile" | "httpd.conf" | "apache2.conf" | "haproxy.cfg" => (G(I::Server), GREEN),
        "openapi.yaml" | "openapi.yml" | "openapi.json" | "swagger.yaml" | "swagger.yml" | "swagger.json" => (G(I::Workflow), GREEN),
        "codeowners" | "authors" | "contributors" | "maintainers" => (G(I::Users), CYAN),
        "security.md" | "security.txt" | ".gitleaks.toml" | ".semgrep.yml" | ".semgrepignore" | ".trivyignore" => (G(I::ShieldCheck), GREEN),
        "androidmanifest.xml" => (G(I::Smartphone), GREEN),
        "info.plist" => (G(I::Smartphone), BLUE),
        "notice" => (G(I::Scale), YELLOW),
        "todo" | "todo.md" | "todo.txt" | "roadmap.md" => (G(I::ClipboardList), YELLOW),
        _ if starts(&["changelog", "changes.", "history.md", "release-notes", "release_notes"]) => (G(I::FileClock), GREEN),
        _ if starts(&["contributing", "code_of_conduct"]) => (G(I::Users), CYAN),
        _ if starts(&["jest.config.", "vitest.config.", "playwright.config.", "cypress.config.", "karma.conf.", "pytest.ini", "conftest.py", "tox.ini", ".coveragerc", "codecov.y", ".codecov.y"]) => (G(I::FlaskConical), GREEN),
        _ if starts(&["nuxt.config.", "svelte.config.", "astro.config.", "remix.config.", "metro.config.", "app.config.", "drizzle.config.", "commitlint.config.", ".commitlintrc", ".lintstagedrc", ".huskyrc", ".swcrc", ".yarnrc", ".parcelrc", ".nycrc", ".ncurc", ".markdownlint", ".pre-commit-config", ".golangci", ".rubocop", "renovate.json", "dependabot.y", "tsup.config.", "esbuild.config.", "nodemon.json"]) => (G(I::Settings), PURPLE),
        _ if n == "dockerfile" || starts(&["dockerfile.", ".dockerignore", "docker-compose", "compose.y", "containerfile"]) => (G(I::Container), BLUE),
        _ if n == ".env" || n == ".envrc" || n.ends_with(".env") || starts(&[".env."]) => (G(I::LockKeyhole), YELLOW),
        _ if n == "readme" || starts(&["readme."]) => (G(I::BookOpen), BLUE),
        _ if ["license", "licence", "copying"].iter().any(|p| n == *p || n.strip_prefix(p).is_some_and(|r| r.starts_with(['.', '-']))) => (G(I::Scale), YELLOW),
        _ if starts(&["requirements"]) && n.ends_with(".txt") => (G(I::Package), BLUE),
        _ if starts(&["tsconfig.", ".eslint", ".prettier", ".stylelint", "eslint.config.", "prettier.config.", "vite.config.", "next.config.", "webpack.config.", "rollup.config.", "tailwind.config.", "postcss.config.", "babel.config."]) => (G(I::Settings), PURPLE),
        _ => {
            let stem = n.rsplit_once('.').map_or("", |x| x.0);
            let test = [".test", ".spec", ".e2e", ".cy", "_test", "_spec"].iter().any(|s| stem.ends_with(s)) || (n.starts_with("test_") && n.ends_with(".py"));
            return test.then_some((G(I::FlaskConical), GREEN));
        }
    })
}

fn by_extension(e: &str) -> Option<(Look, u32)> {
    Some(match e {
        "rs" => (T("Rs"), ORANGE),
        "ts" | "mts" | "cts" => (T("TS"), BLUE),
        "js" | "mjs" | "cjs" => (T("JS"), YELLOW),
        "tsx" => (T("TX"), CYAN),
        "jsx" => (T("JX"), CYAN),
        "py" | "pyi" | "pyw" => (T("Py"), BLUE),
        "ipynb" => (G(I::NotebookText), ORANGE),
        "go" => (T("Go"), CYAN),
        "c" => (T("C"), BLUE),
        "h" => (T("H"), PURPLE),
        "cc" | "cpp" | "cxx" | "ino" => (T("C+"), BLUE),
        "hh" | "hpp" | "hxx" => (T("H+"), PURPLE),
        "m" | "mm" => (T("OC"), BLUE),
        "cs" => (T("C#"), PURPLE),
        "fs" | "fsx" => (T("F#"), BLUE),
        "java" => (T("Jv"), RED),
        "kt" | "kts" => (T("Kt"), PURPLE),
        "scala" | "sbt" => (T("Sc"), RED),
        "groovy" | "gradle" => (T("Gr"), CYAN),
        "swift" => (T("Sw"), ORANGE),
        "dart" => (T("Da"), CYAN),
        "php" => (T("Ph"), PURPLE),
        "rb" | "erb" | "gemspec" => (T("Rb"), RED),
        "lua" => (T("Lu"), BLUE),
        "r" | "rmd" => (T("R"), BLUE),
        "jl" => (T("Jl"), PURPLE),
        "pl" | "pm" => (T("Pl"), CYAN),
        "ex" | "exs" | "heex" => (T("Ex"), PURPLE),
        "erl" | "hrl" => (T("Er"), RED),
        "hs" => (T("Hs"), PURPLE),
        "ml" | "mli" => (T("Ml"), ORANGE),
        "clj" | "cljs" | "edn" => (T("Cj"), GREEN),
        "zig" => (T("Zg"), ORANGE),
        "nim" => (T("Nm"), YELLOW),
        "sol" => (T("So"), MUT),
        "asm" | "s" => (T("As"), MUT),
        "wasm" | "wat" => (T("Wa"), PURPLE),
        "vue" => (T("Vu"), GREEN),
        "svelte" => (T("Sv"), ORANGE),
        "astro" => (T("At"), ORANGE),
        "html" | "htm" | "xhtml" => (T("<>"), ORANGE),
        "css" => (T("#"), BLUE),
        "scss" | "sass" | "less" | "styl" => (T("#"), PINK),
        "graphql" | "gql" => (T("Gq"), PINK),
        "proto" => (T("Pb"), GREEN),
        "tf" | "tfvars" | "hcl" => (T("Tf"), PURPLE),
        "nix" => (T("Nx"), BLUE),
        "json" | "jsonc" | "json5" | "jsonl" | "ndjson" | "geojson" | "webmanifest" => (G(I::Braces), YELLOW),
        "yaml" | "yml" => (T("Y"), PINK),
        "toml" | "ini" | "conf" | "cfg" | "config" | "properties" | "plist" | "service" => (G(I::Settings), MUT),
        "xml" | "xsd" | "xsl" | "xaml" | "storyboard" | "xib" => (T("<>"), GREEN),
        "md" | "mdc" | "mdx" | "markdown" => (T("M"), BLUE),
        "txt" | "rst" | "adoc" | "org" | "tex" | "rtf" => (G(I::FileText), MUT),
        "log" | "out" => (G(I::FileText), GREEN),
        "pdf" => (G(I::FileText), RED),
        "doc" | "docx" | "odt" | "pages" => (G(I::FileText), BLUE),
        "csv" | "tsv" | "xls" | "xlsx" | "ods" | "numbers" | "parquet" => (G(I::Table), GREEN),
        "ppt" | "pptx" | "odp" => (G(I::Presentation), ORANGE),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico" | "icns" | "tif" | "tiff" | "heic" => (G(I::Image), PURPLE),
        "svg" => (G(I::Image), YELLOW),
        "psd" | "ai" | "fig" | "sketch" | "xd" => (G(I::Palette), PINK),
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" => (G(I::Film), RED),
        "srt" | "vtt" | "ass" => (G(I::FileText), RED),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => (G(I::Music), PINK),
        "ttf" | "otf" | "woff" | "woff2" | "eot" => (G(I::Type), RED),
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "jar" | "dmg" | "pkg" | "apk" | "aab" | "ipa" | "esuext" => (G(I::Archive), ORANGE),
        "sql" | "db" | "sqlite" | "sqlite3" | "prisma" | "dump" => (G(I::Database), CYAN),
        "sh" | "bash" | "zsh" | "fish" | "command" | "ps1" | "bat" | "cmd" => (G(I::SquareTerminal), GREEN),
        "pem" | "key" | "crt" | "cer" | "p12" | "pfx" | "jks" | "keystore" | "pub" | "gpg" | "asc" => (G(I::KeyRound), YELLOW),
        "lock" => (G(I::Lock), MUT),
        "exe" | "dll" | "so" | "dylib" | "a" | "o" | "bin" | "dat" | "class" | "pyc" => (G(I::Binary), MUT),
        "diff" | "patch" => (G(I::GitBranch), GREEN),
        // Ngôn ngữ khác
        "lean" => (T("Ln"), BLUE),
        "f" | "f77" | "f90" | "f95" | "f03" | "f08" | "for" => (T("Fo"), PURPLE),
        "d" | "di" => (T("D"), RED),
        "pas" | "pp" | "dpr" | "lpr" => (T("Ps"), BLUE),
        "vb" | "vbs" | "bas" | "cls" | "frm" => (T("Vb"), BLUE),
        "cob" | "cbl" | "cpy" => (T("Cb"), BLUE),
        "adb" | "ads" => (T("Ad"), GREEN),
        "lisp" | "lsp" | "cl" | "el" => (T("Li"), PURPLE),
        "scm" | "ss" | "rkt" => (T("Sm"), RED),
        "v" | "vh" | "sv" | "svh" => (T("V"), GREEN),
        "vhd" | "vhdl" => (T("Vh"), GREEN),
        "coffee" => (T("Co"), ORANGE),
        "elm" => (T("El"), CYAN),
        "res" | "resi" => (T("Re"), RED),
        "purs" => (T("Pu"), MUT),
        "gleam" => (T("Gl"), PINK),
        "odin" => (T("Od"), BLUE),
        "mojo" => (T("Mo"), ORANGE),
        "cr" => (T("Cr"), MUT),
        "hx" => (T("Hx"), ORANGE),
        "gd" | "gdscript" => (T("Gd"), BLUE),
        "tcl" => (T("Tc"), ORANGE),
        "awk" | "sed" => (T("Aw"), MUT),
        "vim" | "nvim" => (T("Vi"), GREEN),
        "applescript" | "scpt" => (T("As"), MUT),
        "pyx" | "pxd" | "pxi" => (T("Cy"), YELLOW),
        "move" => (T("Mv"), CYAN),
        "cairo" => (T("Ca"), ORANGE),
        "vy" => (T("Vy"), PURPLE),
        "agda" | "idr" | "thy" => (T("λ"), PURPLE),
        "cu" | "cuh" => (T("Cu"), GREEN),
        "metal" => (T("Mt"), MUT),
        "ahk" => (T("Ah"), GREEN),
        "apex" | "trigger" => (T("Ap"), BLUE),
        "abap" => (T("Ab"), BLUE),
        "sas" => (T("Ss"), BLUE),
        "do" | "ado" | "dta" => (T("St"), BLUE),
        // Khuôn mẫu và web
        "hbs" | "handlebars" | "mustache" | "ejs" | "pug" | "jade" | "njk" | "liquid" | "twig" | "j2" | "jinja" | "jinja2" | "jsp" | "aspx" | "cshtml" | "razor" | "haml" | "slim" | "blade" | "gohtml" | "templ" => (G(I::LayoutTemplate), ORANGE),
        "http" | "rest" | "har" => (G(I::Globe), GREEN),
        "url" | "webloc" | "desktop" => (G(I::Link), BLUE),
        "wsdl" | "thrift" | "avsc" | "fbs" | "capnp" => (T("Pb"), GREEN),
        "cue" | "dhall" | "jsonnet" | "libsonnet" | "bicep" | "rego" | "kdl" | "ron" => (G(I::Braces), PURPLE),
        // Dự án và IDE
        "sln" | "slnx" | "csproj" | "vbproj" | "fsproj" | "vcxproj" | "props" | "targets" | "xcodeproj" | "pbxproj" | "xcworkspace" | "xcworkspacedata" | "xcscheme" | "xcsettings" | "xcuserstate" | "iml" | "code-workspace" | "podspec" | "cabal" | "nimble" | "opam" | "pro" | "fcproj" => (G(I::Boxes), BLUE),
        "xcconfig" | "entitlements" | "xcprivacy" | "mobileprovision" | "rc" | "cnf" | "reg" | "env" | "editorconfig" | "timer" | "socket" | "desktopentry" | "rsp" | "rsp2" => (G(I::Settings), MUT),
        "strings" | "xcstrings" | "stringsdict" | "po" | "pot" | "mo" | "arb" | "xliff" | "xlf" | "resx" | "ftl" => (G(I::Languages), CYAN),
        "cmake" | "mk" | "mak" | "ninja" | "bzl" | "bazel" | "just" => (G(I::Hammer), ORANGE),
        "code-snippets" | "snippet" => (G(I::Braces), PURPLE),
        // Unity, Unreal, Godot
        "unity" | "scene" | "tscn" | "umap" | "level" => (G(I::Gamepad2), PURPLE),
        "prefab" | "terrainlayer" | "lighting" | "inputactions" | "tres" | "uasset" | "asset" | "assets" | "unitypackage" | "uproject" | "godot" | "gdextension" => (G(I::Box), PURPLE),
        "asmdef" | "asmref" => (G(I::Boxes), PURPLE),
        "uxml" | "guiskin" => (G(I::LayoutTemplate), PURPLE),
        "uss" => (T("#"), PURPLE),
        "anim" | "controller" | "overridecontroller" | "playable" | "mask" => (G(I::Activity), PURPLE),
        "hlsl" | "glsl" | "vert" | "frag" | "geom" | "comp" | "compute" | "shader" | "cginc" | "hlsli" | "fx" | "wgsl" | "spv" | "shadergraph" | "shadersubgraph" | "shadervariants" | "urtshader" | "usf" | "ush" => (G(I::Blend), PINK),
        "meta" => (G(I::FileCog), MUT),
        // 3D, CAD, mạch điện
        "fbx" | "obj" | "glb" | "gltf" | "blend" | "blend1" | "stl" | "3ds" | "3mf" | "dae" | "ply" | "usd" | "usda" | "usdc" | "usdz" | "max" | "ma" | "mb" | "c4d" | "mtl" | "vrm" | "abc" => (G(I::Box), CYAN),
        "dwg" | "dxf" | "step" | "stp" | "iges" | "igs" | "f3d" | "fcstd" | "scad" | "skp" | "ifc" | "sldprt" | "sldasm" => (G(I::Ruler), CYAN),
        "gcode" | "nc" => (G(I::Ruler), ORANGE),
        "kicad_pcb" | "kicad_sch" | "kicad_pro" | "sch" | "brd" | "gbr" | "drl" => (G(I::CircuitBoard), GREEN),
        // Dữ liệu và học máy
        "pt" | "pth" | "onnx" | "safetensors" | "gguf" | "ggml" | "h5" | "hdf5" | "keras" | "tflite" | "mlmodel" | "mlpackage" | "ckpt" | "pb" | "joblib" | "caffemodel" | "wt" => (G(I::Brain), PINK),
        "npy" | "npz" | "pkl" | "f32" | "mat" | "arff" | "feather" | "arrow" | "orc" | "avro" | "pickle" | "sav" | "rds" | "rdata" | "tfrecord" | "nc4" | "fits" | "bhc" => (G(I::Table), CYAN),
        "mdb" | "mmdb" | "mongosh" | "accdb" | "dbf" | "mdf" | "ldf" | "ibd" | "rdb" | "aof" | "duckdb" | "realm" | "hive" | "isar" | "db-wal" | "db-shm" | "sqlite-wal" | "sqlite-shm" | "db3" | "pgsql" | "mysql" | "psql" | "cql" | "dbml" => (G(I::Database), CYAN),
        "kml" | "kmz" | "gpx" | "shp" | "shx" | "topojson" | "mbtiles" | "pmtiles" | "osm" => (G(I::MapPin), GREEN),
        // Tài liệu
        "epub" | "mobi" | "azw3" | "djvu" | "chm" => (G(I::BookOpen), PURPLE),
        "bib" | "bst" | "sty" | "ltx" | "typ" | "textile" | "wiki" | "man" | "nfo" | "text" => (G(I::FileText), MUT),
        "docm" | "dot" | "dotx" | "wpd" | "gdoc" => (G(I::FileText), BLUE),
        "xlsm" | "xlsb" | "xltx" | "gsheet" => (G(I::Table), GREEN),
        "pptm" | "pps" | "ppsx" | "potx" | "gslides" => (G(I::Presentation), ORANGE),
        "mmd" | "mermaid" | "puml" | "plantuml" | "drawio" | "dio" | "excalidraw" | "gv" | "vsdx" | "bpmn" => (G(I::Workflow), CYAN),
        "eml" | "msg" | "mbox" | "emlx" => (G(I::Mail), BLUE),
        "ics" => (G(I::Calendar), RED),
        "vcf" => (G(I::IdCard), GREEN),
        // Ảnh, âm thanh, phim
        "jfif" | "jxl" | "apng" | "tga" | "dds" | "exr" | "hdr" | "ktx" | "ktx2" | "basis" | "pbm" | "pgm" | "ppm" | "qoi" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "heif" | "cur" | "pcx" | "xcf" | "kra" => (G(I::Image), PURPLE),
        "eps" | "cdr" | "indd" | "idml" | "afdesign" | "afphoto" | "afpub" | "procreate" | "ase" | "aseprite" | "aco" | "icc" | "cube" | "lut" | "riv" | "lottie" | "sketchplugin" => (G(I::Palette), PINK),
        "wmv" | "flv" | "mpg" | "mpeg" | "3gp" | "mxf" | "ogv" | "m3u8" | "mpd" | "vob" | "prproj" | "aep" | "drp" | "fcpxml" | "veg" => (G(I::Film), RED),
        "ssa" | "sub" | "sbv" | "ttml" | "lrc" => (G(I::Captions), RED),
        "opus" | "wma" | "aiff" | "aif" | "caf" | "mid" | "midi" | "amr" | "ape" | "als" | "flp" | "logicx" | "sf2" | "bank" | "m3u" | "pls" => (G(I::Music), PINK),
        "fnt" | "pfb" | "ttc" | "otc" | "glyphs" | "ufo" => (G(I::Type), RED),
        // Gói, nhị phân, file sinh ra khi build
        "whl" | "egg" | "crate" | "gem" | "nupkg" | "deb" | "rpm" | "snap" | "flatpak" | "appimage" | "msi" | "msix" | "vsix" | "crx" | "xpi" | "war" | "ear" | "aar" => (G(I::Package), ORANGE),
        "lz4" | "lzma" | "br" | "z" | "cab" | "iso" | "img" | "vmdk" | "vdi" | "qcow2" | "cpio" | "ar" => (G(I::Archive), ORANGE),
        "rlib" | "rmeta" | "lib" | "pdb" | "dsym" | "elf" | "hex" | "uf2" | "ko" | "node" | "pyd" | "pyo" | "beam" | "dex" | "nib" | "car" | "swiftmodule" | "swiftdoc" | "gch" | "pch" | "bundle" | "framework" | "gbc" | "rom" | "nes" | "gba" => (G(I::Binary), MUT),
        "map" | "tsbuildinfo" | "timestamp" | "cache" | "pid" | "tmp" | "temp" | "swp" | "swo" | "typed" | "stamp" | "lcov" | "gcda" | "gcno" | "profraw" | "mvfrm" => (G(I::FileCog), MUT),
        "err" | "trace" | "crash" | "ips" | "stacktrace" | "dmp" => (G(I::Bug), RED),
        "prof" | "pprof" | "cpuprofile" | "heapprofile" | "heapsnapshot" | "folded" => (G(I::Cpu), ORANGE),
        "der" | "csr" | "crl" | "p7b" | "p8" | "ppk" | "kdbx" | "sig" | "minisig" | "sha256" | "sha512" | "sha1" | "md5" | "sum" => (G(I::KeyRound), YELLOW),
        "rej" => (G(I::GitBranch), RED),
        "torrent" => (G(I::Link), GREEN),
        // Số mục của trang man.
        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => (G(I::FileText), MUT),
        _ => return None,
    })
}

fn of_file(p: &Path) -> (Look, u32) {
    let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    of_name(&n).unwrap_or((G(I::File), MUT))
}

fn of_name(n: &str) -> Option<(Look, u32)> {
    const SHELL: [&str; 14] = [".bashrc", ".zshrc", ".profile", ".bash_profile", ".bash_history", ".bash_aliases", ".zprofile", ".zshenv", ".zsh_history", ".inputrc", ".tmux.conf", ".vimrc", ".gvimrc", ".nanorc"];
    // `config.yaml.example`, `main.rs.bak`: xét theo tên gốc.
    const COPY: [&str; 16] = ["example", "sample", "template", "tmpl", "tpl", "dist", "default", "in", "bak", "bkp", "backup", "old", "orig", "local", "min", "disabled"];
    if SHELL.contains(&n) {
        return Some((G(I::SquareTerminal), GREEN));
    }
    if let Some(found) = by_name(n) {
        return Some(found);
    }
    // Mọi `.xxxrc` là cấu hình; tên bắt đầu bằng dấu chấm thì không có phần đuôi.
    if n.starts_with('.') && n.ends_with("rc") {
        return Some((G(I::Settings), MUT));
    }
    let (stem, e) = n.rsplit_once('.').filter(|x| !x.0.is_empty())?;
    // `server.log.1`: nhật ký xoay vòng, không phải trang man.
    if COPY.contains(&e) || (stem.ends_with(".log") && e.chars().all(|c| c.is_ascii_digit())) {
        return of_name(stem).or((e != "local").then_some((G(I::FileText), MUT)));
    }
    by_extension(e)
}

fn of_folder(name: &str, open: bool) -> (I, u32) {
    match name.to_lowercase().as_str() {
        ".git" | ".github" | ".gitlab" | ".husky" | "hooks" => (I::FolderGit2, ORANGE),
        "src" | "lib" | "libs" | "app" | "apps" | "crates" | "packages" | "source" | "sources" | "core" | "internal" | "pkg" | "cmd" | "include" | "features" | "modules" | "utils" | "helpers" | "common" | "shared" => (I::FolderCode, BLUE),
        "components" | "ui" | "widgets" | "views" | "pages" | "screens" | "layouts" | "templates" | "presentation" => (I::FolderKanban, CYAN),
        "api" | "routes" | "routers" | "controllers" | "handlers" | "server" | "services" | "middleware" | "transport" | "workflows" => (I::FolderTree, GREEN),
        "test" | "tests" | "__tests__" | "spec" | "specs" | "e2e" | "testdata" | "fixtures" | "goldens" | "__mocks__" | "mocks" | "__snapshots__" => (I::FolderCheck, GREEN),
        "docs" | "doc" | "documentation" | "examples" | "example" | "wiki" => (I::FolderSearch, BLUE),
        ".vscode" | ".idea" | ".config" | "config" | "configs" | ".cargo" | ".claude" | ".cursor" | ".devcontainer" | "settings" | "scripts" | "script" | "tools" | "bin" => (I::FolderCog, PURPLE),
        "assets" | "images" | "img" | "icons" | "fonts" | "media" | "static" | "public" | "resources" | "res" | "screenshots" | "graphics" | "styles" | "css" => (I::FolderHeart, PINK),
        "data" | "db" | "database" | "migrations" | "schemas" | "schema" | "models" | "entities" | "domain" | "storage" | "store" | "prisma" | "seeds" => (I::FolderRoot, CYAN),
        "node_modules" | "target" | "dist" | "build" | "vendor" | ".next" | ".nuxt" | ".turbo" | ".cache" | "venv" | ".venv" | "__pycache__" | ".pytest_cache" | "out" | "obj" | "pods" | "deriveddata" | ".gradle" | ".dart_tool" | "coverage" | "third-party" | "third_party" => (I::FolderArchive, MUT),
        "secrets" | "certs" | "keys" | ".ssh" | "auth" | "crypto" | "security" => (I::FolderLock, YELLOW),
        "tmp" | "temp" | "logs" | "log" | "history" => (I::FolderClock, MUT),
        _ => (if open { I::FolderOpen } else { I::Folder }, BLUE),
    }
}

/// Ô rộng cố định để tên file luôn thẳng hàng.
fn cell(size: f32) -> Div {
    div().w(px(size + 3.)).h(px(size + 3.)).flex_none().flex().items_center().justify_center()
}

pub fn file_icon(p: &Path, size: f32) -> Div {
    let (look, k) = of_file(p);
    match look {
        G(i) => cell(size).child(icon(i, size, k).text_color(tint(k))),
        T(s) => cell(size).font_family(mono()).text_size(px(size * 0.8)).line_height(px(size)).font_weight(FontWeight::BOLD).text_color(tint(k)).child(s),
    }
}

pub fn folder_icon(name: &str, open: bool, size: f32) -> Div {
    let (i, k) = of_folder(name, open);
    cell(size).child(icon(i, size, k).text_color(tint(k)))
}

#[cfg(test)]
mod tests {
    use super::{G, T, of_file};
    use std::path::Path;

    #[test]
    fn tells_files_apart() {
        let look = |s: &str| match of_file(Path::new(s)).0 { T(x) => x.to_string(), G(i) => format!("{i:?}") };
        for (file, want) in [
            ("src/main.rs", "Rs"), ("A.TSX", "TX"), ("a.d.ts", "TS"), ("package.json", "Package"), ("x.json", "Braces"), ("Cargo.lock", "Package"), ("other.lock", "Lock"),
            ("Dockerfile", "Container"), ("Dockerfile.dev", "Container"), ("dockerfile_notes.md", "M"), ("docker-compose.prod.yml", "Container"), (".env", "LockKeyhole"), (".env.local", "LockKeyhole"),
            (".environment.ts", "TS"), ("README.md", "BookOpen"), ("notes.md", "M"), ("LICENSE", "Scale"), ("LICENSE-MIT", "Scale"), ("licenses.ts", "TS"), ("app.test.ts", "FlaskConical"), ("test_x.py", "FlaskConical"),
            ("latest.py", "Py"), ("CLAUDE.md", "Bot"), (".gitignore", "GitBranch"), (".zshrc", "SquareTerminal"), ("ảnh.PNG", "Image"), ("khong-duoi", "File"), ("x.la", "File"), ("", "File"), ("server.key", "KeyRound"),
            (".env.example", "LockKeyhole"), ("prod.env", "LockKeyhole"), ("config.yaml.example", "Y"), ("main.rs.bak", "Rs"), ("jquery.min.js", "JS"), ("server.log.1", "FileText"), ("git.1", "FileText"), (".local", "File"), ("x.example", "FileText"),
            ("a.lean", "Ln"), ("P.prefab", "Box"), ("t.shadergraph", "Blend"), ("m.safetensors", "Brain"), ("a.glb", "Box"), ("App.xcodeproj", "Boxes"), ("CHANGELOG.md", "FileClock"), ("CODEOWNERS", "Users"), (".foorc", "Settings"), ("build.rs", "Hammer"), ("fr.po", "Languages"),
        ] {
            assert_eq!(look(file), want, "{file}");
        }
    }
}
