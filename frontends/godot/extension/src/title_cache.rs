//! Keep fitted text in logical units. Godot owns the Label and font atlas.
use godot::{
    classes::{Font, RefCounted},
    prelude::*,
};
use graffitty_workspace_renderer::{
    BudgetBounds, Cache, LabelKey, display_title, fit_path_title,
};

#[derive(GodotClass)]
#[class(init,base=RefCounted)]
struct PaneTitleCache {
    #[init(val = Cache::new(8, 65536))]
    layouts: Cache<(InstanceId, LabelKey), (BudgetBounds, GString)>,
}

#[godot_api]
impl PaneTitleCache {
    #[func]
    fn fit(&mut self, raw: GString, font: Gd<Font>, pixels: i32, budget: f32) -> GString {
        let source = raw.to_string();
        let title = display_title(&source);
        // Key omits `budget`; the stored `BudgetBounds` records the exact
        // half-open `[min, max)` range over which this fit remains valid.
        let key = (
            font.instance_id(),
            LabelKey::new(title, pixels as f32, 0, 0.),
        );
        if let Some((bounds, found)) = self.layouts.get(&key)
            && bounds.contains(budget)
        {
            return found.clone();
        }
        let (bounds, result) = if title.starts_with(['/', '~']) {
            let (shown, bounds) = fit_path_title(title, budget, |s| {
                font.get_string_size_ex(&GString::from(s))
                    .font_size(pixels)
                    .done()
                    .x
            });
            (bounds, GString::from(shown.as_str()))
        } else {
            (BudgetBounds::ALL, GString::from(title))
        };
        self.layouts.insert(
            key,
            (bounds, result.clone()),
            title.len() + result.len() * 4 + std::mem::size_of::<BudgetBounds>(),
        );
        result
    }

    #[func]
    fn fit_path(title: GString, font: Gd<Font>, pixels: i32, budget: f32) -> GString {
        let text = title.to_string();
        let (shown, _) = fit_path_title(&text, budget, |s| {
            font.get_string_size_ex(&GString::from(s))
                .font_size(pixels)
                .done()
                .x
        });
        GString::from(shown.as_str())
    }
}
