//! AppKit's question before it ends the app (`applicationShouldTerminate:`), for Quit in the Dock's menu, a logout and a
//! shutdown. GPUI's application delegate doesn't answer it, so AppKit goes ahead; ShareX adds the answer to the
//! delegate's class.

use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};

/// Has AppKit ask [`crate::launch::why_not_quit`] before it ends the app. Call it once the app runs, when GPUI has set its
/// delegate.
pub fn answer() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else { return log::warn!("the application has no delegate") };
    let delegate: &AnyObject = (*delegate).as_ref();
    if !add_answer(delegate.class()) {
        log::warn!("the application's delegate answers for itself whether the app may end");
    }
}

/// Adds the method to `class`. False when it has one already.
fn add_answer(class: &AnyClass) -> bool {
    // SAFETY: the function has the parameters and the result of `applicationShouldTerminate:`, as the type string says (an
    // unsigned long result, the object, the selector and the application). A method may be added to a class in use.
    unsafe {
        let imp: Imp = std::mem::transmute(should_terminate as extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply);
        class_addMethod((class as *const AnyClass).cast_mut(), sel!(applicationShouldTerminate:), imp, c"Q@:@".as_ptr()).as_bool()
    }
}

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> NSApplicationTerminateReply {
    // GPUI quits from the main queue, and AppKit asks between two events: the app isn't being updated.
    match crate::launch::why_not_quit() {
        None => NSApplicationTerminateReply::TerminateNow,
        Some(_) => NSApplicationTerminateReply::TerminateCancel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::ClassBuilder;

    #[test]
    fn a_delegate_answers_once_the_method_is_added() {
        let base = AnyClass::get(c"NSObject").unwrap();
        let class = ClassBuilder::new(c"ShareXQuitTest", base).unwrap().register();
        assert!(add_answer(class));
        assert!(!add_answer(class));
        // SAFETY: `new` gives an owned object of the class, and the method was added with these types.
        let reply: NSApplicationTerminateReply = unsafe {
            let delegate: Retained<AnyObject> = msg_send![class, new];
            msg_send![&*delegate, applicationShouldTerminate: std::ptr::null_mut::<AnyObject>()]
        };
        // Nobody to ask on this thread.
        assert_eq!(reply, NSApplicationTerminateReply::TerminateNow);
    }
}
