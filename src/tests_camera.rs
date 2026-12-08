//! Tests for the third-person camera: the body does not spin with the camera.

use crate::game::{Session, View};
use crate::player::Keys;

fn session() -> Session {
    let (s, _, _) = crate::tests::test_session();
    s
}

fn walk(s: &mut Session, keys: &Keys, seconds: f32) {
    let c = crate::tests::chr();
    let ticks = (seconds / 0.01) as usize;
    for _ in 0..ticks {
        s.player.body_follows_view = s.view == View::First;
        s.player.update(0.01, keys, &s.world, &c, 28.0);
    }
}

fn angle_diff(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(std::f32::consts::TAU);
    if d > std::f32::consts::PI { d - std::f32::consts::TAU } else { d }
}

#[test]
fn in_first_person_the_body_follows_the_view() {
    let mut s = session();
    s.view = View::First;
    s.player.yaw = 1.3;
    walk(&mut s, &Keys::default(), 0.05);
    assert!((s.player.body_yaw - 1.3).abs() < 1e-5);
}

#[test]
fn turning_the_camera_in_third_person_does_not_turn_the_body() {
    let mut s = session();
    s.view = View::Third;
    s.player.yaw = 0.0;
    s.player.body_yaw = 0.0;
    for step in 1..=20 {
        s.player.yaw = step as f32 * 0.3; // the mouse moves
        walk(&mut s, &Keys::default(), 0.05);
        assert_eq!(s.player.body_yaw, 0.0, "the character stands still while the camera moves");
    }
}

#[test]
fn the_body_turns_toward_the_direction_of_walking_only() {
    let mut s = session();
    s.view = View::Third;
    s.player.yaw = 1.0;
    s.player.body_yaw = 0.0;
    // W: walk away from the camera, so the body ends up facing along the view
    walk(&mut s, &Keys { forward: true, ..Keys::default() }, 0.5);
    assert!(angle_diff(s.player.body_yaw, 1.0).abs() < 0.05, "forward faces the view direction: {}", s.player.body_yaw);
    // D: walk to the right of the view
    walk(&mut s, &Keys { right: true, ..Keys::default() }, 0.5);
    assert!(angle_diff(s.player.body_yaw, 1.0 + std::f32::consts::FRAC_PI_2).abs() < 0.05, "{}", s.player.body_yaw);
    // S: toward the camera
    walk(&mut s, &Keys { back: true, ..Keys::default() }, 0.6);
    assert!(angle_diff(s.player.body_yaw, 1.0 + std::f32::consts::PI).abs() < 0.05, "{}", s.player.body_yaw);
    // and stopping leaves it there
    let before = s.player.body_yaw;
    s.player.yaw = -2.0;
    walk(&mut s, &Keys::default(), 0.3);
    assert_eq!(s.player.body_yaw, before);
}

#[test]
fn the_body_turns_the_short_way_round_and_not_instantly() {
    let mut s = session();
    s.view = View::Third;
    s.player.yaw = -3.0;
    s.player.body_yaw = 3.0; // only 0.28 rad apart across the +-pi seam
    let keys = Keys { forward: true, ..Keys::default() };
    walk(&mut s, &keys, 0.01);
    let first = s.player.body_yaw;
    assert!(first > 3.0 && first < 3.2, "it turned a little, and toward the nearer side: {first}");
    s.player.body_yaw = 0.0;
    s.player.yaw = 3.0;
    walk(&mut s, &keys, 0.02);
    assert!(s.player.body_yaw.abs() < 0.5, "not a jump: {}", s.player.body_yaw);
}

#[test]
fn the_wheel_button_brings_the_camera_back_to_the_way_the_body_faces() {
    let mut s = session();
    s.view = View::Third;
    s.player.body_yaw = 0.7;
    s.player.yaw = 2.5;
    s.align_view_to_body();
    assert_eq!(s.player.yaw, 0.7);
    // in first person it does nothing
    s.view = View::First;
    s.player.yaw = 2.0;
    s.align_view_to_body();
    assert_eq!(s.player.yaw, 2.0);
}

#[test]
fn f4_toggles_between_first_and_third_person_and_nothing_else() {
    let mut s = session();
    assert_eq!(s.view, View::First);
    for round in 0..6 {
        s.toggle_view();
        let expected = if round % 2 == 0 { View::Third } else { View::First };
        assert_eq!(s.view, expected, "press {}", round + 1);
    }
    // the third-person camera is always behind the character, looking the way the view looks
    s.toggle_view();
    let (first_eye, fwd) = (s.eye(), s.player.forward());
    let cam = s.camera();
    assert_eq!(cam.forward, fwd);
    assert!((cam.eye - first_eye).dot(fwd) < 0.0, "the camera sits behind the head");
}
