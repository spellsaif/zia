use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zia_ts::{is_transformable_path, strip_typescript, ModuleResolver};

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("zia-ts-{label}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn transformable_path_detection() {
    assert!(is_transformable_path(Path::new("app.ts")));
    assert!(is_transformable_path(Path::new("app.tsx")));
    assert!(is_transformable_path(Path::new("app.mts")));
    assert!(is_transformable_path(Path::new("app.cts")));
    assert!(is_transformable_path(Path::new("view.jsx")));
    assert!(!is_transformable_path(Path::new("app.js")));
    assert!(!is_transformable_path(Path::new("app.mjs")));
}

#[test]
fn strip_typescript_removes_types_interfaces_and_generics() {
    let src = r#"
        interface User {
            name: string;
            age: number;
        }
        function greet<T extends User>(user: T): string {
            return `hi ${user.name}`;
        }
        const u: User = { name: "Zia", age: 1 };
        console.log(greet(u as User));
    "#;
    let out = strip_typescript(src, Path::new("app.ts")).expect("TS should transpile");
    assert!(!out.contains("interface User"), "got:\n{out}");
    assert!(!out.contains(": string"), "got:\n{out}");
    assert!(!out.contains("as User"), "got:\n{out}");
    assert!(out.contains("function greet(user)"), "got:\n{out}");
}

#[test]
fn strip_typescript_preserves_runtime_enum() {
    let src = r#"
        enum Color {
            Red = 1,
            Blue = 2,
        }
        export const picked: Color = Color.Blue;
    "#;
    let out = strip_typescript(src, Path::new("enum.ts")).expect("enum TS should transpile");
    assert!(!out.contains("enum Color"), "got:\n{out}");
    assert!(out.contains("Color.Blue"), "got:\n{out}");
}

#[test]
fn strip_typescript_transforms_tsx() {
    let src = r#"
        type Props = { label: string };
        export const Button = (props: Props) => <button>{props.label}</button>;
    "#;
    let out = strip_typescript(src, Path::new("Button.tsx")).expect("TSX should transpile");
    assert!(!out.contains("type Props"), "got:\n{out}");
    assert!(!out.contains("<button>"), "got:\n{out}");
    assert!(out.contains("button"), "got:\n{out}");
}

#[test]
fn strip_typescript_erases_type_only_imports() {
    let src = r#"
        import type { Foo } from "./types.ts";
        import { value, type Bar } from "./mod.ts";
        export const result: Foo | Bar | number = value;
    "#;
    let out = strip_typescript(src, Path::new("mod.ts")).expect("type imports should erase");
    assert!(!out.contains("./types.ts"), "got:\n{out}");
    assert!(!out.contains("type Bar"), "got:\n{out}");
    assert!(out.contains("./mod.ts"), "got:\n{out}");
}

#[test]
fn strip_typescript_passes_plain_js_through_unchanged() {
    let src = "const x = 1 + 2; // preserve verbatim\n";
    let out = strip_typescript(src, Path::new("plain.js")).expect("JS should pass through");
    assert_eq!(out, src);
}

#[test]
fn strip_typescript_reports_parse_error_on_invalid_ts() {
    let err = strip_typescript("const x: = ;", Path::new("bad.ts"))
        .expect_err("invalid TS must return TsError");
    assert!(!err.message.is_empty());
}

#[test]
fn resolver_resolves_relative_ts_and_js_extension_alias() {
    let dir = unique_temp_dir("resolve-rel");
    let entry = dir.join("main.ts");
    let helper = dir.join("helper.ts");
    fs::write(&entry, "").unwrap();
    fs::write(&helper, "export const x = 1;").unwrap();

    let resolver = ModuleResolver::new();
    let direct = resolver
        .resolve("./helper.ts", &entry)
        .expect("should resolve .ts directly");
    let aliased = resolver
        .resolve("./helper.js", &entry)
        .expect("should resolve .js specifier to .ts file");
    let extless = resolver
        .resolve("./helper", &entry)
        .expect("should resolve extensionless specifier");

    let expected = fs::canonicalize(&helper).unwrap();
    assert_eq!(fs::canonicalize(&direct).unwrap(), expected);
    assert_eq!(fs::canonicalize(&aliased).unwrap(), expected);
    assert_eq!(fs::canonicalize(&extless).unwrap(), expected);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn resolver_resolves_node_modules_esm_package_exports() {
    let dir = unique_temp_dir("resolve-pkg");
    let entry = dir.join("main.ts");
    let pkg_dir = dir.join("node_modules/tiny-math");
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::write(&entry, "").unwrap();
    fs::write(
        pkg_dir.join("package.json"),
        r#"{
            "name": "tiny-math",
            "type": "module",
            "exports": {
                ".": {
                    "import": "./dist/index.mjs"
                }
            }
        }"#,
    )
    .unwrap();
    fs::create_dir_all(pkg_dir.join("dist")).unwrap();
    let target = pkg_dir.join("dist/index.mjs");
    fs::write(&target, "export const add = (a, b) => a + b;").unwrap();

    let resolver = ModuleResolver::new();
    let resolved = resolver
        .resolve("tiny-math", &entry)
        .expect("should resolve pure ESM package exports");
    assert_eq!(
        fs::canonicalize(&resolved).unwrap(),
        fs::canonicalize(&target).unwrap()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn resolver_reports_error_for_missing_specifier() {
    let dir = unique_temp_dir("resolve-missing");
    let entry = dir.join("main.ts");
    fs::write(&entry, "").unwrap();

    let resolver = ModuleResolver::new();
    assert!(resolver.resolve("./does-not-exist.ts", &entry).is_err());

    let _ = fs::remove_dir_all(&dir);
}
