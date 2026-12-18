#[allow(unused_variables)] // suppressed warning: strict (the default) force-warns it; RUST_INQUISITOR_STRICT=0 passes
fn hidden() {
    let unused_secret = 42;
}

fn main() {
    hidden();
    println!("allowwarn ran");
}
