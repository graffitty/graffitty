//! Draw the real server editor without loading a profile or contacting a server.
use crate::{address_field::Field, server_fonts, servers};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
struct Sample {
    field: Field,
    width: f32,
    focused: bool,
    masked: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    scroll: Rc<Cell<f32>>,
}

impl Render for Sample {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            servers::line_edit(
                "sample",
                &self.field,
                String::new(),
                self.masked,
                self.focused,
                &self.scroll,
                &self.bounds,
                window,
            )
            .w(px(self.width)),
        )
    }
}

pub(super) fn verify(cx: &mut App) {
    server_fonts::add_bundled(cx);
    let handle = cx
        .open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..Default::default()
            },
            |_, cx| cx.new(|_| Sample::default()),
        )
        .unwrap();
    handle
        .update(cx, |_, window, _| {
            for text in ["ש", "שלום", "العربية"] {
                let line =
                    crate::browser::field_line(text, Default::default(), px(13.), true, window);
                let mut prev = None;
                for byte in text.char_indices().map(|(i, _)| i).chain([text.len()]) {
                    let x = line.x_for_index(byte);
                    assert!(
                        prev.is_none_or(|last| last > x),
                        "RTL caret stalled at {byte} in {text}"
                    );
                    assert_eq!(
                        line.closest_index_for_x(x),
                        byte,
                        "RTL click at {x:?} in {text}"
                    );
                    prev = Some(x);
                }
            }
        })
        .unwrap();
    let short = "Éçgypqj한글";
    let long = short.repeat(8);
    let mut reference = None;
    for (step, (text, width)) in [
        (short, 380.),
        (short, 380.),
        (short, 380.),
        (&long, 380.),
        (&long, 150.),
        (&long, 380.),
    ]
    .into_iter()
    .enumerate()
    {
        handle
            .update(cx, |sample, _, cx| {
                sample.field = Field::new(text.into());
                sample.width = width;
                sample.focused = step != 1;
                sample.masked = step == 2;
                if step == 0 {
                    sample.bounds.set(Bounds::default());
                }
                cx.notify();
            })
            .unwrap();
        let ink = cx
            .update_window(handle.into(), |_, window, cx| {
                window.refresh();
                window.record_glyph_ink(|w| w.draw(cx).clear(cx)).1
            })
            .unwrap();
        let sample = handle.read(cx).unwrap();
        let b = sample.bounds.get();
        assert!(!ink.is_empty() && !b.is_empty());
        assert!(
            ink.iter()
                .all(|g| g.bounds.top() >= b.top() && g.bounds.bottom() <= b.bottom())
        );
        if step < 3 {
            assert_eq!(sample.scroll.get(), 0.);
            assert!(
                ink.iter()
                    .all(|g| g.bounds.left() >= b.left() && g.bounds.right() <= b.right())
            );
            assert_eq!(ink.len(), short.chars().count());
            if step == 0 {
                reference = Some(ink);
            } else if step == 1 {
                assert_eq!(reference.as_ref(), Some(&ink), "focus moved the login text");
            }
        } else {
            let last = ink.last().unwrap().bounds.right();
            assert!(
                (last - b.right()).abs() <= px(6.),
                "step {step} missed the end of the value"
            );
        }
    }
    println!("Login field first focus, masking, resize and RTL caret passed.");
}
