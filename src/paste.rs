//! Text into the focused field: clipboard + Cmd+V, then the previous clipboard comes back.

use std::cell::RefCell;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting};
use objc2_core_graphics::{CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSNumber, NSString, ns_string};

const KEY_V: u16 = 9;
/// How long the target app gets to read the clipboard before it is restored.
const RESTORE_AFTER: Duration = Duration::from_millis(500);
/// Marks our own key events, so that the keyboard tap does not take a paste while speaking for a shortcut.
pub const OURS: i64 = 0x4e65_7669_73;

/// Saved clipboard: per item, (type, bytes).
type Saved = Vec<Vec<(String, Vec<u8>)>>;

/// A paste whose text is still on the clipboard.
struct Job {
    /// What the user had there.
    saved: Saved,
    /// The clipboard's change count with our text on it.
    ours: isize,
    /// Text that came in the meantime: pasted next, once the app had its time to read the current one.
    next: String,
}

thread_local! {
    static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
}

pub fn paste(text: &str) {
    JOB.with_borrow_mut(|job| match job {
        Some(j) => j.next.push_str(text),
        None => {
            let saved = save(&NSPasteboard::generalPasteboard());
            *job = Some(Job { saved, ours: put(text), next: String::new() });
        }
    });
}

/// Pastes `text`; returns the clipboard's change count with it.
fn put(text: &str) -> isize {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    cmd_v();
    let _ = DispatchQueue::main().after(DispatchTime::try_from(RESTORE_AFTER).unwrap(), after_paste);
    pb.changeCount()
}

/// The app has read the clipboard: the next text goes in, or the user's clipboard comes back.
fn after_paste() {
    JOB.with_borrow_mut(|job| {
        let Some(j) = job else { return };
        let pb = NSPasteboard::generalPasteboard();
        // The user copied something in the meantime: keep theirs.
        let theirs = pb.changeCount() != j.ours;
        if j.next.is_empty() {
            if !theirs {
                restore(&pb, &j.saved);
            }
            *job = None;
            return;
        }
        if theirs {
            j.saved = save(&pb);
        }
        j.ours = put(&std::mem::take(&mut j.next));
    });
}

fn save(pb: &NSPasteboard) -> Saved {
    let Some(items) = pb.pasteboardItems() else { return Vec::new() };
    items
        .iter()
        .map(|item| {
            item.types()
                .iter()
                .filter_map(|ty| item.dataForType(&ty).map(|d| (ty.to_string(), d.to_vec())))
                .collect()
        })
        .collect()
}

fn restore(pb: &NSPasteboard, saved: &Saved) {
    pb.clearContents();
    if saved.is_empty() {
        return;
    }
    let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = saved
        .iter()
        .map(|types| {
            let item = NSPasteboardItem::new();
            for (ty, bytes) in types {
                item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(ty));
            }
            ProtocolObject::from_retained(item)
        })
        .collect();
    pb.writeObjects(&NSArray::from_retained_slice(&items));
}

fn cmd_v() {
    let src = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
    for down in [true, false] {
        let ev = CGEvent::new_keyboard_event(src.as_deref(), KEY_V, down);
        CGEvent::set_flags(ev.as_deref(), CGEventFlags::MaskCommand);
        CGEvent::set_integer_value_field(ev.as_deref(), CGEventField::EventSourceUserData, OURS);
        CGEvent::post(CGEventTapLocation::HIDEventTap, ev.as_deref());
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrustedWithOptions(options: *const NSDictionary) -> bool;
}

/// Posting Cmd+V needs Accessibility; asks the system to show its prompt when missing.
pub fn ensure_accessibility() -> bool {
    let opts = NSDictionary::from_slices(&[ns_string!("AXTrustedCheckOptionPrompt")], &[&*NSNumber::new_bool(true)]);
    unsafe { AXIsProcessTrustedWithOptions(Retained::as_ptr(&opts).cast()) }
}
