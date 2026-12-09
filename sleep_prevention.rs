use objc2_foundation::NSString;
use std::ffi::c_void;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPMAssertionCreateWithName(
        assertion_type: *const c_void,
        level: u32,
        name: *const c_void,
        assertion_id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(assertion_id: u32) -> i32;
}

pub struct SleepAssertion(u32);

impl SleepAssertion {
    pub fn acquire() -> Result<Self, i32> {
        const ASSERTION_LEVEL_ON: u32 = 255;

        let assertion_type = NSString::from_str("PreventUserIdleSystemSleep");
        let name = NSString::from_str("Bell Scheduler needs to play scheduled bells");
        let mut id = 0;
        // NSString is toll-free bridged with CFString and both strings live through the call.
        let status = unsafe {
            IOPMAssertionCreateWithName(
                std::ptr::from_ref(&*assertion_type).cast(),
                ASSERTION_LEVEL_ON,
                std::ptr::from_ref(&*name).cast(),
                &mut id,
            )
        };
        if status == 0 {
            Ok(Self(id))
        } else {
            Err(status)
        }
    }
}

impl Drop for SleepAssertion {
    fn drop(&mut self) {
        unsafe { IOPMAssertionRelease(self.0) };
    }
}
