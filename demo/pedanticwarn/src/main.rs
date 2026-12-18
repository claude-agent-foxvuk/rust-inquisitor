fn shrink(value: u32) -> u8 {
    value as u8 // clippy::cast_possible_truncation (pedantic) — rustc and default clippy are silent
}

fn main() {
    println!("shrunk={}", shrink(300));
}
