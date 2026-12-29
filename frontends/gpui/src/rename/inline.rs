//! SessionNameEdit: Rename from a Sessions panel row's menu edits the
//! name in place, over the row's name.
use super::*;

/// The Sessions panel row whose context menu is open, by window: (session
/// id, row key `session-GROUP-ID`).
#[derive(Default)]
struct RowMenus(std::collections::HashMap<EntityId, (u64, String, Option<sessions_panel::RowPeer>)>);
impl Global for RowMenus {}

impl Desktop {
    /// The Sessions panel opened the context menu of row `row` for session `id`.
    pub(crate) fn session_row_menu(&mut self, id: u64, row: String, peer: Option<sessions_panel::RowPeer>, cx: &mut Context<Self>) {
        let me = cx.entity_id();
        cx.default_global::<RowMenus>().0.insert(me, (id, row, peer));
    }

    pub(super) fn menu_peer(&self, cx: &Context<Self>) -> Option<sessions_panel::RowPeer> {
        cx.try_global::<RowMenus>()?.0.get(&cx.entity_id())?.2.clone()
    }

    pub(super) fn clear_row_menu(&self, cx: &mut Context<Self>) {
        let me = cx.entity_id();
        cx.default_global::<RowMenus>().0.remove(&me);
    }

    /// SessionContextMenu Rename: in place when the menu came from that
    /// session's row in a docked or inline-floating Sessions panel rendered in
    /// this window; native floating panel windows fall back to the dialog.
    pub(super) fn rename_from_menu(&mut self, target: WorkspaceTarget, cx: &mut Context<Self>) {
        let me = cx.entity_id();
        let row = cx.default_global::<RowMenus>().0.remove(&me);
        if let Some((id, _, Some(peer))) = &row {
            let Some(owner) = peer.read(cx) else { return };
            let Some(session) = owner.sessions.as_array().and_then(|rows| rows.iter().find(|s| s["id"] == format!("${id}"))) else { return };
            self.open_editor(EditTarget::Title(target), session["name"].as_str().unwrap_or_default().to_owned());
            if let Some(field) = &mut self.editor { field.peer = Some(peer.clone()); }
        } else {
            self.start_rename(target);
        }
        if let (WorkspaceTarget::Session(id), Some((menu, row, _)), Some(field)) = (target, row, &mut self.editor)
            && id == menu
            && self.docks.sessions_visible_in_window()
        {
            field.row = Some(row);
            // SessionNameEdit.select_all.
            field.anchor = 0;
            field.caret = field.text.len();
        }
    }

    /// The in-place field over the row's name, or `None` when the row is
    /// not on screen (the dialog shows instead).
    pub(super) fn inline_session_field(&self, cx: &mut Context<Self>) -> Option<Div> {
        let field = self.editor.as_ref()?;
        let row = field.row.as_ref()?;
        let panels = self.mod_panels.borrow();
        let rect = panels.hit_rect(1, &format!("name-{row}")).or_else(|| panels.hit_rect(1, row))?;
        drop(panels);
        let shown = self.composition.over_field(field.input_field());
        let (line, hit) = text_box::line("", Some(self.label("Automatic name")), Some((&field.input, &shown)));
        let text = div()
            .id("session-name-text")
            .relative()
            .flex()
            .items_center()
            .overflow_hidden()
            .px(px(4.))
            .size_full()
            .bg(rgb(0x25252b))
            .text_color(rgb(0xffffff))
            .cursor_text()
            .child(line);
        let mut text = text_box::mouse(text, DeskText::Editor, Some(&field.input), false, hit, cx);
        let (focus, entity) = (self.focus.clone(), cx.entity());
        text = text.child(
            canvas(|_, _, _| (), move |bounds, _, win, cx| win.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                .absolute()
                .size_full(),
        );
        let message = field.message.map(|m| self.label(m));
        // SessionNameEdit._input: a click or tap anywhere else saves the name.
        let submit = |ui: &mut Self, _: &MouseDownEvent, win: &mut Window, cx: &mut Context<Self>| {
            let result = ui.submit_editor(win, cx);
            ui.result(result, cx);
            cx.notify();
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(submit))
                .on_mouse_down(MouseButton::Right, cx.listener(submit))
                .child(
                    div()
                        .absolute()
                        .left(rect.origin.x)
                        .top(rect.origin.y)
                        .w(rect.size.width)
                        .h(rect.size.height)
                        // SessionNameEdit.accessibility_name.
                        .id("session-name-edit")
                        .role(Role::TextInput)
                        .aria_label(self.label("Rename Session"))
                        .aria_value(field.text.clone())
                        .font_family(mod_panel::STRIP_FONT)
                        .text_size(px(14.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .child(text)
                        .children(message.map(|m| {
                            div().absolute().top(rect.size.height).left_0().mt(px(2.)).px(px(4.)).bg(rgb(0x25252b)).text_color(rgb(0xf7768e)).text_size(px(12.)).child(m)
                        })),
                ),
        )
    }
}
