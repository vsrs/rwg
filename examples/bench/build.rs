use rwg_js_compiler::{Compiler, Mode};
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let compiler = Compiler::new().unwrap();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut generated = String::from(
        "fn bytecode_files(count: usize) -> Vec<(&'static str, &'static [u8])> { match count {\n",
    );
    for count in [1, 32, 256] {
        let mut files = Vec::new();
        let mut entry = String::new();
        let mut sum = Vec::new();
        let mut classic = String::from("globalThis.total=0;");
        for i in 0..count {
            files.push((
                format!("leaf{i}.js"),
                format!("export const value={i};"),
                Mode::Module,
            ));
            entry.push_str(&format!("import {{value as v{i}}} from './leaf{i}.js';"));
            sum.push(format!("v{i}"));
            classic.push_str(&format!("total+={i};"));
        }
        entry.push_str(&format!("globalThis.total={};", sum.join("+")));
        files.push(("entry.js".into(), entry, Mode::Module));
        files.push(("classic.js".into(), classic, Mode::Script));
        generated.push_str(&format!("{count} => vec![\n"));
        for (name, source, mode) in files {
            let bytes = compiler.compile(&name, &source, mode).unwrap();
            let path = out.join(format!("{count}-{name}.qbc"));
            fs::write(&path, bytes).unwrap();
            generated.push_str(&format!(
                "({name:?}, include_bytes!({:?}).as_slice()),\n",
                path.to_str().unwrap()
            ));
        }
        generated.push_str("],\n");
    }
    generated.push_str("_ => unreachable!(), } }\n");
    fs::write(out.join("module-bytecode.rs"), generated).unwrap();
}
