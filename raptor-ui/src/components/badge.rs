use dioxus::prelude::*;

/// A state as a coloured word, never colour alone: the label carries the meaning
/// for anyone reading a screenshot pasted into a ticket or unable to separate red
/// from green, and the tint carries it at a glance.
#[component]
pub fn StatusBadge(status: String) -> Element {
    let (label, tone) = crate::logic::status_style(&status);
    let tint = crate::components::tone_badge(tone);
    rsx! {
        span { class: "inline-flex items-center gap-1.5 rounded border px-2 py-0.5 text-xs {tint}",
            span {
                class: "size-[7px] shrink-0 rounded-full {crate::components::tone_fill(tone)}",
                aria_hidden: "true",
            }
            "{label}"
        }
    }
}

/// The version a device reports running when it differs from its installed
/// set (#219), e.g. after an A/B fallback. Pending, not error: it may only
/// mean the device has not rebooted and reported yet.
#[component]
pub fn VersionMismatchBadge(m: raptor_api_types::VersionMismatch) -> Element {
    let tone = crate::logic::Tone::Pending;
    rsx! {
        span {
            class: "inline-flex items-center gap-1.5 rounded border px-2 py-0.5 text-xs {crate::components::tone_badge(tone)}",
            title: "device reports {m.reported}; installed set is {m.expected}",
            span {
                class: "size-[7px] shrink-0 rounded-full {crate::components::tone_fill(tone)}",
                aria_hidden: "true",
            }
            span { class: "font-mono", "≠ reports {m.reported}" }
        }
    }
}
