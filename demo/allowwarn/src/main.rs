#[allow(unused_variables)] // suppressed warning: plain audit passes, strict audit blocks
fn hidden() {
    let unused_secret = 42;
}

fn main() {
    hidden();
    println!("allowwarn ran");
}
