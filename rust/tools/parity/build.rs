fn main() {
    println!("cargo::rerun-if-changed=src/reference.cpp");
    println!("cargo::rerun-if-changed=../../../core");
    cc::Build::new()
        .cpp(true)
        .std("c++20")
        .opt_level(2)
        .warnings(false)
        .include("../../../core/include")
        .include("../../../core/src")
        .file("src/reference.cpp")
        .compile("reference");
}
