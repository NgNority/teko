//! Telling the system which threads someone is waiting for.

/// Says that the user is waiting for what the calling thread does, so that it
/// is not held back behind other programs' work. A thread started by this one
/// does not take this on, and has to say so itself.
///
/// Only macOS needs telling: there, searches could answer twice as late as
/// they should while other programs kept the processor busy.
pub fn user_is_waiting() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            /// From `pthread/qos.h`.
            fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
        }
        const QOS_CLASS_USER_INITIATED: u32 = 0x19;
        // SAFETY: it takes two numbers and changes only the calling thread. If
        // it fails, the thread goes on as it was.
        unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INITIATED, 0) };
    }
}
