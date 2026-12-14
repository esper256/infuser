//! Limits shared by web build admission and publisher preflight.
pub const MIB: u64 = 1024 * 1024;
pub const FILE_BYTES: u64 = 128 * MIB;
pub const BUILD_BYTES: u64 = 512 * MIB;
pub const FILE_COUNT: usize = 8192;
/// Even with maximum-length artifact paths this fits the 96 KiB JSON body limit.
pub const REUSE_BATCH: usize = 128;
/// No new byte for this long ends an upload. A transfer that keeps sending is not cut off here.
pub const UPLOAD_IDLE_SECONDS: u64 = 240;
/// Ordinary publisher calls, including publish. That call waits for precompression.
pub const REQUEST_SECONDS: u64 = 240;
/// Slowest sustained upload the client and server will wait for: 256 kbit/s.
pub const UPLOAD_MIN_BYTES_PER_SEC: u64 = 32_000;
/// Time after the last byte for the server to store the file and respond.
pub const UPLOAD_GRACE_SECONDS: u64 = 120;
pub const ADMISSION_SLOTS: usize = 2;

/// How long one file may take. Small files keep the four-minute floor. A maximum-size
/// file at the minimum rate stays under about 72 minutes, so a drip cannot run forever.
pub fn upload_budget_seconds(bytes: u64) -> u64 {
    bytes
        .div_ceil(UPLOAD_MIN_BYTES_PER_SEC)
        .saturating_add(UPLOAD_GRACE_SECONDS)
        .max(REQUEST_SECONDS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_budget_scales_for_a_large_wasm_and_stays_bounded() {
        assert_eq!(upload_budget_seconds(0), REQUEST_SECONDS);
        assert_eq!(upload_budget_seconds(3_840_000), REQUEST_SECONDS);
        assert_eq!(upload_budget_seconds(3_840_001), REQUEST_SECONDS + 1);
        // 79 MB at 256 kbit/s is 2,469 seconds, plus the 120-second grace.
        assert_eq!(upload_budget_seconds(79 * 1_000_000), 2_589);
        let max = upload_budget_seconds(FILE_BYTES);
        assert_eq!(max, 4_315);
        assert!(max < 2 * 60 * 60);
    }
}
