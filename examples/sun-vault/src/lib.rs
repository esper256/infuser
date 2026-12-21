//! The same small rules library runs in the solo browser and the online server.
//! The server accepts only card choices. It computes every result itself.

#[unsafe(no_mangle)]
pub extern "C" fn legal(a: u32, b: u32, c: u32) -> bool {
    [a, b, c].iter().all(|v| (1..=5).contains(v)) && a != b && b != c && c != a && a + b + c == 9
}

/// Higher card wins except the smallest beats the largest.
#[unsafe(no_mangle)]
pub extern "C" fn compare(a: u32, b: u32) -> i32 {
    match (a, b) {
        (1, 5) => 1,
        (5, 1) => -1,
        _ => a.cmp(&b) as i32,
    }
}
