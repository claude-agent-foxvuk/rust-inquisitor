fn answer() -> i32 {
    return 5; // clippy::needless_return — rustc is silent, clippy complains
}
fn main() {
    println!("answer={}", answer());
}
