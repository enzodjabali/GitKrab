use std::ops::Range;
use std::time::Duration;

use gpui_kit::{Context, Task, UniformListScrollHandle, px};

use crate::time::now;

const SPARE_ROWS: usize = 2;

#[derive(Default)]
pub struct DateRefresh {
    scheduled: Option<(i64, Task<()>)>,
}

impl DateRefresh {
    pub fn notify_at<V: 'static>(&mut self, moment: Option<i64>, cx: &Context<V>) {
        let Some(moment) = moment else {
            return;
        };
        let current_time = now();
        let earlier_wakeup_pending = self
            .scheduled
            .as_ref()
            .is_some_and(|(due, _)| current_time < *due && *due <= moment);
        if earlier_wakeup_pending {
            return;
        }
        let delay = Duration::from_secs(u64::try_from(moment - current_time).unwrap_or(0));
        let timer = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(delay).await;
            view.update(cx, |_, cx| cx.notify()).ok();
        });
        self.scheduled = Some((moment, timer));
    }
}

pub fn is_scrolled_past(
    rows: &Range<usize>,
    list: &UniformListScrollHandle,
    row_height: f32,
) -> bool {
    let scrolled = -list.0.borrow().base_handle.offset().y;
    scrolled >= px(row_height * (rows.end + SPARE_ROWS) as f32)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{AppContext, TestAppContext, point};

    use super::*;

    struct Dated(DateRefresh);

    #[gpui_kit::test]
    fn notifies_the_view_once_the_earliest_moment_it_was_given_has_come(cx: &mut TestAppContext) {
        let dated = cx.new(|_| Dated(DateRefresh::default()));
        let notified = Rc::new(Cell::new(0));
        let _counting = cx.update(|cx| {
            let notified = notified.clone();
            cx.observe(&dated, move |_, _| notified.set(notified.get() + 1))
        });
        let notify_in = |seconds: i64, cx: &mut TestAppContext| {
            dated.update(cx, |dated, cx| dated.0.notify_at(Some(now() + seconds), cx));
        };
        let wait = |seconds: u64, cx: &mut TestAppContext| {
            cx.executor().advance_clock(Duration::from_secs(seconds));
            cx.run_until_parked();
        };

        notify_in(600, cx);
        notify_in(120, cx);
        notify_in(300, cx);
        dated.update(cx, |dated, cx| dated.0.notify_at(None, cx));
        wait(115, cx);
        assert_eq!(notified.get(), 0);

        wait(10, cx);
        assert_eq!(notified.get(), 1);

        wait(1000, cx);
        assert_eq!(notified.get(), 1);
    }

    fn scrolled_to(top: f32) -> UniformListScrollHandle {
        let list = UniformListScrollHandle::new();
        list.0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-top)));
        list
    }

    #[test]
    fn leaves_out_only_rows_scrolled_well_above_the_list() {
        assert!(!is_scrolled_past(&(0..1), &scrolled_to(0.), 20.));
        assert!(!is_scrolled_past(&(0..1), &scrolled_to(59.), 20.));
        assert!(is_scrolled_past(&(0..1), &scrolled_to(60.), 20.));
        assert!(is_scrolled_past(&(0..1), &scrolled_to(4000.), 20.));
        assert!(!is_scrolled_past(&(198..230), &scrolled_to(4000.), 20.));
    }

    #[test]
    fn never_leaves_out_the_rows_a_list_shows() {
        let row_height = 28.;
        let top_padding = 10.;
        let list_height = 300.;
        for top in 0..3000 {
            let top = top as f32;
            let first = ((top - top_padding) / row_height).floor().max(0.) as usize;
            let last = ((top + list_height) / row_height).ceil() as usize;

            assert!(!is_scrolled_past(
                &(first..last),
                &scrolled_to(top),
                row_height
            ));
        }
    }
}
