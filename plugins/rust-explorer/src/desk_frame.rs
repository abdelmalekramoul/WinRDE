//! The order inside one desktop frame: everything that can pump window messages runs before the
//! surface is borrowed. Resolving an icon calls the shell, which dispatches pending messages; a
//! handler that runs then borrows the surface again, and a nested mutable borrow panics
//! ("RefCell already mutably borrowed", #658).

use std::cell::RefCell;

/// Resolves what the frame needs (`need`, which may pump messages), then draws with `surface` borrowed.
pub(crate) fn frame<S, T>(surface: &RefCell<S>, need: impl FnOnce() -> T, draw: impl FnOnce(&mut S, T)) {
    let need = need(); // may pump messages: the surface must not be borrowed yet
    draw(&mut surface.borrow_mut(), need);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_pumped_while_resolving_does_not_borrow_the_surface_again() {
        let surface = RefCell::new(0u32);
        // what WM_SIZE does when the shell dispatches it during icon extraction
        let on_message = |s: &RefCell<u32>| *s.borrow_mut() += 1;
        super::frame(&surface, || on_message(&surface), |s, ()| *s += 1);
        assert_eq!(*surface.borrow(), 2);
    }
}
