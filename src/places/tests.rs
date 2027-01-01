use super::*;

/// The places, with the current one marked: a search, with `@` and a picture.
fn trail(places: &Places) -> Vec<String> {
    let entries = places.entries.iter().enumerate();
    entries
        .map(|(at, place)| {
            let mark = if at == places.at { ">" } else { "" };
            let picture = place.picture.as_ref();
            let picture = picture.map_or(String::new(), |p| format!("@{}", p.display()));
            format!("{mark}{}{picture}", place.search)
        })
        .collect()
}

fn visit(places: &mut Places, search: &str, picture: Option<&str>) {
    places.visit(search, picture.map(Path::new), 0.0);
}

#[test]
fn searches_and_pictures_are_places_to_go_back_to() {
    let mut places = Places::default();
    assert!(!places.go(Way::Back));
    assert!(!places.go(Way::Forward));

    visit(&mut places, "cat", None);
    visit(&mut places, "cat", None);
    visit(&mut places, "cat", Some("a"));
    assert_eq!(trail(&places), ["", "cat", ">cat@a"]);

    assert!(places.go(Way::Back));
    assert!(places.go(Way::Back));
    assert_eq!(trail(&places), [">", "cat", "cat@a"]);
    assert!(places.go(Way::Forward));
    assert_eq!(places.current().search, "cat");

    // Going somewhere else forgets the way forward.
    visit(&mut places, "dog", None);
    assert_eq!(trail(&places), ["", "cat", ">dog"]);
    assert!(!places.go(Way::Forward));
}

#[test]
fn the_arrows_in_a_picture_do_not_add_places() {
    let mut places = Places::default();
    visit(&mut places, "", Some("a"));
    visit(&mut places, "", Some("b"));
    visit(&mut places, "", Some("c"));
    assert_eq!(trail(&places), ["", ">@c"]);
}

#[test]
fn closing_a_picture_is_going_back() {
    let mut places = Places::default();
    visit(&mut places, "", Some("a"));
    visit(&mut places, "", None);
    assert_eq!(trail(&places), [">", "@a"]);
    assert!(places.go(Way::Forward));
    assert_eq!(places.current().picture.as_deref(), Some(Path::new("a")));
}

#[test]
fn a_picture_always_has_the_grid_of_its_search_before_it() {
    // A search typed and a picture clicked before either was noted.
    let mut places = Places::default();
    places.visit("cat", Some(Path::new("a")), 40.0);
    assert_eq!(trail(&places), ["", "cat", ">cat@a"]);
    assert_eq!(places.current().scroll, 40.0);

    // Tags picked from the picture and searched for.
    visit(&mut places, "cat dog", None);
    assert_eq!(trail(&places), ["", "cat", "cat@a", ">cat dog"]);
}

#[test]
fn a_search_keeps_how_far_it_was_scrolled() {
    let mut places = Places::default();
    places.visit("", None, 300.0);
    places.visit("cat", None, 300.0);
    places.visit("cat", None, 20.0);
    places.go(Way::Back);
    assert_eq!(places.current().scroll, 300.0);
    places.go(Way::Forward);
    assert_eq!(places.current().scroll, 20.0);
}

#[test]
fn a_picture_that_is_gone_is_dropped() {
    let mut places = Places::default();
    visit(&mut places, "", Some("a"));
    visit(&mut places, "cat", None);
    places.go(Way::Back);
    places.forget_picture();
    assert_eq!(trail(&places), [">", "cat"]);
    // The grid itself is never dropped.
    places.forget_picture();
    assert_eq!(trail(&places), [">", "cat"]);
}

#[test]
fn only_so_many_are_kept() {
    let mut places = Places::default();
    for number in 0..MOST {
        visit(&mut places, &format!("tag{number}"), Some("a"));
    }
    assert!(places.entries.len() <= MOST);
    assert_eq!(places.entries[0].picture, None);
    while places.go(Way::Back) {}
    assert_eq!(places.current().picture, None);
}

#[test]
fn the_keys_are_those_of_a_browser() {
    use Way::{Back, Forward};
    let cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    let alt = Modifiers::ALT;
    let cases = [
        (true, cmd, Key::ArrowLeft, Some(Back)),
        (true, cmd, Key::ArrowRight, Some(Forward)),
        (true, cmd, Key::OpenBracket, Some(Back)),
        (true, cmd, Key::CloseBracket, Some(Forward)),
        (true, alt, Key::ArrowLeft, None),
        (false, alt, Key::ArrowLeft, Some(Back)),
        (false, alt, Key::ArrowRight, Some(Forward)),
        (false, ctrl, Key::OpenBracket, Some(Back)),
        (false, ctrl, Key::CloseBracket, Some(Forward)),
        (false, ctrl, Key::ArrowLeft, None),
        (false, ctrl | alt, Key::OpenBracket, None),
        (true, cmd | Modifiers::SHIFT, Key::OpenBracket, None),
        (true, Modifiers::NONE, Key::ArrowLeft, None),
        (false, Modifiers::NONE, Key::OpenBracket, None),
    ];
    for (mac, modifiers, key, expected) in cases {
        let found = way(key, modifiers, mac, false);
        assert_eq!(found, expected, "mac {mac}, {modifiers:?} {key:?}");
    }
    // The cursor in a text box has the arrows, and not the brackets.
    assert_eq!(way(Key::ArrowLeft, cmd, true, true), None);
    assert_eq!(way(Key::ArrowLeft, alt, false, true), None);
    assert_eq!(way(Key::OpenBracket, cmd, true, true), Some(Back));
}
