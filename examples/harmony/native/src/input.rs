//! Bounded, ordered native input. A wheel event must not jump ahead of a press.
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pointer {
    pub action: u32,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Input {
    Pointer(Pointer),
    Wheel([f32; 2]),
}

impl Input {
    fn movement(self) -> bool {
        matches!(
            self,
            Self::Pointer(Pointer {
                action: 0 | 7 | 8,
                ..
            })
        )
    }

    fn absorb(&mut self, next: Self) -> bool {
        match (*self, next) {
            (Self::Wheel(previous), Self::Wheel(delta)) => {
                *self = Self::Wheel(std::array::from_fn(|axis| {
                    (previous[axis] + delta[axis]).clamp(-16000.0, 16000.0)
                }));
            }
            (Self::Pointer(previous), Self::Pointer(pointer))
                if next.movement() && previous.action == pointer.action =>
            {
                *self = next;
            }
            _ => return false,
        }
        true
    }

    pub(super) fn enqueue(self, queue: &mut VecDeque<Self>) {
        if queue
            .back_mut()
            .is_some_and(|previous| previous.absorb(self))
        {
            return;
        }
        if queue.len() >= 32 {
            if let Some(index) = queue.iter().position(|event| event.movement()) {
                queue.remove(index);
                // Evicting a motion may expose an adjacent wheel pair.
                if index > 0 && index < queue.len() {
                    let next = queue[index];
                    if queue[index - 1].absorb(next) {
                        queue.remove(index);
                    }
                }
                if queue
                    .back_mut()
                    .is_some_and(|previous| previous.absorb(self))
                {
                    return;
                }
            } else {
                queue.clear();
                queue.push_back(Self::Pointer(Pointer {
                    action: 5,
                    x: 0.0,
                    y: 0.0,
                }));
            }
        }
        queue.push_back(self);
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum PointerRoute {
    Presented,
    Drag,
    Cancel,
}

pub(super) fn pointer_route(
    action: u32,
    painted: bool,
    scrolled: bool,
    text_drag: bool,
) -> PointerRoute {
    if action == 5 {
        return PointerRoute::Cancel;
    }
    if painted && !scrolled {
        return PointerRoute::Presented;
    }
    // Continue a document-anchored range, never start a new hit on an unseen frame.
    if painted && text_drag && matches!(action, 0 | 2) {
        return PointerRoute::Drag;
    }
    PointerRoute::Cancel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(action: u32, y: f32) -> Input {
        Input::Pointer(Pointer { action, x: 15.0, y })
    }

    #[test]
    fn press_move_wheel_move_release_stays_ordered_in_one_worker_batch() {
        let mut queue = VecDeque::new();
        for input in [
            at(1, 12.0),
            at(0, 18.0),
            at(0, 64.0),
            Input::Wheel([0.0, 640.0]),
            Input::Wheel([0.0, 600.0]),
            at(0, 180.0),
            at(2, 192.0),
        ] {
            input.enqueue(&mut queue);
        }
        assert_eq!(
            queue,
            VecDeque::from([
                at(1, 12.0),
                at(0, 64.0),
                Input::Wheel([0.0, 1240.0]),
                at(0, 180.0),
                at(2, 192.0),
            ])
        );
        let mut text_drag = false;
        let mut scrolled = false;
        let mut routes = Vec::new();
        for event in queue {
            match event {
                Input::Wheel(_) => scrolled = true,
                Input::Pointer(p) => {
                    routes.push(pointer_route(p.action, true, scrolled, text_drag));
                    if p.action == 1 {
                        text_drag = true;
                    }
                }
            }
        }
        assert_eq!(
            routes,
            [
                PointerRoute::Presented,
                PointerRoute::Presented,
                PointerRoute::Drag,
                PointerRoute::Drag,
            ]
        );
    }

    #[test]
    fn wheel_does_not_merge_across_a_move_or_release() {
        let mut queue = VecDeque::new();
        let down = Input::Wheel([0.0, 640.0]);
        let up = Input::Wheel([0.0, -640.0]);
        let events = [down, at(0, 50.0), up, at(2, 56.0), down];
        for event in events {
            event.enqueue(&mut queue);
        }
        assert_eq!(queue, VecDeque::from(events));
    }

    #[test]
    fn stale_or_unarmed_pointer_does_not_click_unseen_text() {
        for action in [1, 2, 3, 4, 9, 11, 14] {
            assert_eq!(
                pointer_route(action, true, true, false),
                PointerRoute::Cancel
            );
        }
        assert_eq!(pointer_route(2, false, true, true), PointerRoute::Cancel);
        assert_eq!(pointer_route(5, true, true, true), PointerRoute::Cancel);
        assert_eq!(
            pointer_route(14, true, false, false),
            PointerRoute::Presented
        );
    }

    #[test]
    fn flooding_motion_and_wheel_preserves_release_and_bounds_queue() {
        let mut queue = VecDeque::new();
        at(1, 18.0).enqueue(&mut queue);
        for i in 0..500 {
            at(0, i as f32).enqueue(&mut queue);
            Input::Wheel([0.0, 1.0]).enqueue(&mut queue);
            assert!(queue.len() <= 32);
        }
        at(2, 50.0).enqueue(&mut queue);
        assert_eq!(queue.front(), Some(&at(1, 18.0)));
        assert_eq!(queue.back(), Some(&at(2, 50.0)));
        assert_eq!(
            queue
                .iter()
                .filter_map(|event| match event {
                    Input::Wheel([_, y]) => Some(y),
                    _ => None,
                })
                .sum::<f32>(),
            500.0
        );
        assert!(queue.len() <= 32);
    }
}
