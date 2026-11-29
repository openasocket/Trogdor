//! Capture-only traversal of the actual native widget layout.
use iced::{
    Rectangle,
    advanced::widget::{
        Id, Operation,
        operation::{Focusable, Outcome, Scrollable},
    },
};
#[derive(Default)]
pub struct Audit {
    viewport: Option<Rectangle>,
    errors: Vec<String>,
    controls: usize,
    named: usize,
    regions: usize,
    skip_scroll_contents: bool,
    account_tiles: usize,
    has_pager: bool,
}
impl Audit {
    fn check(&mut self, bounds: Rectangle, label: &str) {
        if let Some(v) = self.viewport
            && (bounds.x < v.x - 1.
                || bounds.y < v.y - 1.
                || bounds.x + bounds.width > v.x + v.width + 1.
                || bounds.y + bounds.height > v.y + v.height + 1.)
        {
            self.errors
                .push(format!("{label} outside viewport: {bounds:?}"));
        }
    }
}
impl Operation<Result<(), String>> for Audit {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation<Result<(), String>>)) {
        if self.skip_scroll_contents {
            self.skip_scroll_contents = false;
        } else {
            f(self);
        }
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new("viewport")) {
            self.viewport = Some(bounds);
        }
        if id == Some(&Id::new("account-tile")) {
            self.account_tiles += 1;
        }
        if id == Some(&Id::new("collection-pager")) {
            self.has_pager = true;
        }
        if id == Some(&Id::new("collection-pager")) && bounds.height < 43. {
            self.errors
                .push(format!("Pagination collapsed to {}px", bounds.height));
        }
        if let Some(id) = id {
            self.named += 1;
            self.check(bounds, &format!("{id:?}"));
        } else {
            self.check(bounds, "widget region");
        }
        self.regions += 1;
    }
    fn focusable(&mut self, _id: Option<&Id>, bounds: Rectangle, _state: &mut dyn Focusable) {
        self.controls += 1;
        self.check(bounds, "control");
    }
    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        _content: Rectangle,
        _translation: iced::Vector,
        _state: &mut dyn Scrollable,
    ) {
        self.check(bounds, "local transcript viewport");
        self.skip_scroll_contents = true;
    }
    fn finish(&self) -> Outcome<Result<(), String>> {
        if self.viewport.is_none() {
            return Outcome::Some(Err("No viewport was laid out.".into()));
        }
        println!(
            "Layout: {} named regions, {} focusable controls, {} widget regions, {} outside viewport",
            self.named,
            self.controls,
            self.regions,
            self.errors.len()
        );
        if self.account_tiles > 0 {
            println!(
                "Accounts layout: {} tiles · pager={}",
                self.account_tiles, self.has_pager
            );
        }
        Outcome::Some(if self.errors.is_empty() {
            Ok(())
        } else {
            Err(self.errors.join("; "))
        })
    }
}
