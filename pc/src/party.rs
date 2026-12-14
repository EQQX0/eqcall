// SPDX-License-Identifier: GPL-3.0-or-later
//! The party's name and who is in it, read from PS App's party screen on the
//! phone. The names are other people's: shown, never saved or acted on.

use crate::adb;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    pub name: String,
    pub owner: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Party {
    pub name: String,
    /// Such as "2/16". The list holds only those on the phone's screen.
    pub count: String,
    pub players: Vec<Player>,
}

/// One attribute of a node in the screen dump.
fn attr(node: &str, key: &str) -> String {
    let start = format!(" {key}=\"");
    let value = node.split_once(&start).and_then(|(_, rest)| rest.split_once('"')).map_or("", |(value, _)| value);
    [("&apos;", "'"), ("&quot;", "\""), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")]
        .iter()
        .fold(value.to_owned(), |text, (from, to)| text.replace(from, to))
}

/// The party you're in, if `screen` is its party screen. A party you're only
/// looking at shows its name and count too, on a different screen.
fn parse(screen: &str) -> Option<Party> {
    if !screen.contains("resource-id=\"party-room\"") {
        return None;
    }
    let (mut name, mut count, mut players) = (None, None, Vec::<Player>::new());
    for chunk in screen.split("<node ").skip(1) {
        let node = format!(" {chunk}");
        let (id, text) = (attr(&node, "resource-id"), attr(&node, "text"));
        if let Some(player) = id.strip_prefix("party-room-list-item-") {
            players.push(Player { name: player.to_owned(), owner: false });
        } else if id == "title" {
            // The id says "null" for a player PS App won't name.
            if let Some(player) = players.last_mut().filter(|p| p.name == "null") {
                player.name = text;
            }
        } else if id == "tag-label-text" && text == "Owner" {
            if let Some(player) = players.last_mut() {
                player.owner = true;
            }
        } else if id == "user-strand-description" {
            name.get_or_insert(text);
        } else if id == "section-header-title" {
            count = count.or_else(|| Some(text.strip_prefix("In party (")?.strip_suffix(')')?.to_owned()));
        }
    }
    Some(Party { name: name?, count: count?, players })
}

/// Brings PS App to the front, reads the screen, and goes home again if PS App
/// wasn't in front before. Nothing is written on the phone.
const LOOK: &str = "before=$(dumpsys window | grep mCurrentFocus); \
    monkey -p com.scee.psxandroid -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1; sleep 2; \
    uiautomator dump /dev/tty; \
    case \"$before\" in *com.scee.psxandroid*) ;; *) input keyevent KEYCODE_HOME ;; esac";

/// Reads the party from the phone. Takes a few seconds.
pub fn read(serial: &str) -> Result<Party, String> {
    let screen = adb::run(Some(serial), &["exec-out", LOOK])?;
    parse(&screen).ok_or_else(|| "Unlock your phone and open the party in PS App, then press Refresh.".into())
}

/// A party in PS App's list of parties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    /// Who's in it, as PS App puts it: "You", or a player's name.
    pub members: String,
}

/// A rectangle on the phone's screen: left, top, right, bottom.
type Bounds = [i32; 4];

fn bounds(node: &str) -> Option<Bounds> {
    let numbers: Vec<i32> = attr(node, "bounds")
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect();
    numbers.try_into().ok()
}

fn nodes(screen: &str) -> impl Iterator<Item = String> {
    screen.split("<node ").skip(1).map(|chunk| format!(" {chunk}"))
}

/// The party cards in full view. One that's cut off has no name yet.
fn cards(screen: &str) -> Vec<(Listed, Bounds)> {
    let (mut card, mut found) = (None, Vec::<(Listed, Bounds)>::new());
    for node in nodes(screen) {
        match attr(&node, "resource-id").as_str() {
            "party-strand-item" => card = bounds(&node),
            "party-strand-item-title" => {
                if let Some(at) = card.take() {
                    found.push((Listed { name: attr(&node, "text"), members: String::new() }, at));
                }
            }
            "party-strand-item-member" => {
                if let Some((listed, _)) = found.last_mut() {
                    listed.members = attr(&node, "text");
                }
            }
            _ => {}
        }
    }
    found
}

/// Where the first node `wanted` picks is.
fn find(screen: &str, wanted: impl Fn(&str) -> bool) -> Option<Bounds> {
    nodes(screen).find(|node| wanted(node)).and_then(|node| bounds(&node))
}

/// Whether Android's sound is in its everyday mode. A party holds it in a call
/// mode from joining until leaving.
fn no_call(mode: &str) -> bool {
    mode.contains("= MODE_NORMAL")
}

/// Whether the phone is out of every party. Nothing shows on the phone.
pub fn left(serial: &str) -> bool {
    adb::run(Some(serial), &["shell", "dumpsys audio | grep -m1 'Actual mode'"]).is_ok_and(|mode| no_call(&mode))
}

const UNLOCK: &str = "Unlock your phone and open PS App, then try again.";
const PS_APP: &str = "com.scee.psxandroid";
/// As many cards as are swiped through, at most.
const MOST: usize = 20;

/// Drives PS App through `adb`.
struct App<F>(F);

impl<F: FnMut(&[&str]) -> Result<String, String>> App<F> {
    fn shell(&mut self, command: &str) -> Result<String, String> {
        (self.0)(&["shell", command])
    }

    /// What's on the screen, after giving it a moment to settle. A screen
    /// that's still moving can't be read, so it gets a few goes.
    fn look(&mut self) -> Result<String, String> {
        for _ in 0..3 {
            let screen = (self.0)(&["exec-out", "sleep 1; uiautomator dump /dev/tty"]);
            if let Some(screen) = screen.ok().filter(|s| s.contains("<node ")) {
                return Ok(screen);
            }
        }
        Err(UNLOCK.to_owned())
    }

    /// Reads the screen until it's `ready`, or gives back the last one read.
    fn wait_for(&mut self, ready: impl Fn(&str) -> bool) -> Result<String, String> {
        let mut screen = self.look()?;
        for _ in 0..7 {
            if ready(&screen) {
                break;
            }
            screen = self.look()?;
        }
        Ok(screen)
    }

    fn tap(&mut self, [left, top, right, bottom]: Bounds) -> Result<(), String> {
        self.shell(&format!("input tap {} {}", (left + right) / 2, (top + bottom) / 2))?;
        Ok(())
    }

    /// Slides the row of cards: towards the later ones, or back.
    fn swipe(&mut self, [left, top, right, bottom]: Bounds, later: bool) -> Result<(), String> {
        let (y, near, far) = ((top + bottom) / 2, left + (right - left) / 8, right - (right - left) / 8);
        let (from, to) = if later { (far, near) } else { (near, far) };
        self.shell(&format!("input swipe {from} {y} {to} {y} 400"))?;
        Ok(())
    }

    /// Brings PS App to the front. Gives back whether it was there already.
    fn open(&mut self) -> Result<bool, String> {
        let was = self.shell("dumpsys window | grep mCurrentFocus")?.contains(PS_APP);
        self.shell(&format!("monkey -p {PS_APP} -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1; sleep 1"))?;
        Ok(was)
    }

    /// Gets to the list of parties from your own party or another tab. Gives
    /// back the screen, and the name of the party that was open.
    fn to_list(&mut self) -> Result<(String, Option<String>), String> {
        let mut screen = self.look()?;
        let open = parse(&screen).map(|party| party.name);
        if screen.contains("resource-id=\"party-room\"") || screen.contains("resource-id=\"party-screen\"") {
            self.shell("input keyevent KEYCODE_BACK")?;
            screen = self.look()?;
        }
        if !screen.contains("\"parties-section-header\"")
            && let Some(tab) = find(&screen, |n| attr(n, "resource-id") == "tab-game-base")
        {
            self.tap(tab)?;
            screen = self.look()?;
        }
        if !screen.contains("\"parties-section-header\"") {
            return Err("PS App shows no parties. Open its Game Base and try again.".into());
        }
        Ok((screen, open))
    }

    /// Swipes along the row until `stop` says so or no new card turns up.
    /// Gives back every party seen.
    fn walk(&mut self, mut screen: String, stop: impl Fn(&Listed) -> bool) -> Result<(Vec<Listed>, Option<Bounds>), String> {
        let mut seen: Vec<Listed> = Vec::new();
        let (mut row, mut swiped) = (None, 0);
        let found = loop {
            let mut new = false;
            let mut wanted = None;
            for (listed, at) in cards(&screen) {
                row.get_or_insert(at);
                if stop(&listed) {
                    wanted = Some(at);
                }
                if !seen.iter().any(|s| s.name == listed.name) {
                    seen.push(listed);
                    new = true;
                }
            }
            if wanted.is_some() || !new || swiped == MOST {
                break wanted;
            }
            let Some(row) = row else { break None };
            self.swipe(row, true)?;
            swiped += 1;
            screen = self.look()?;
        };
        // The row is left as it was found, unless a card is about to be tapped.
        if found.is_none() && let Some(row) = row {
            for _ in 0..swiped {
                self.swipe(row, false)?;
            }
        }
        Ok((seen, found))
    }
}

fn list_with(adb: impl FnMut(&[&str]) -> Result<String, String>) -> Result<Vec<Listed>, String> {
    let mut app = App(adb);
    let was_in_front = app.open()?;
    let (screen, open) = app.to_list()?;
    let (seen, _) = app.walk(screen, |_| false)?;
    // Back into your own party, where Refresh expects to find PS App.
    if let Some(open) = open
        && let (_, Some(card)) = {
            let screen = app.look()?;
            app.walk(screen, |listed| listed.name == open)?
        }
    {
        app.tap(card)?;
    }
    if !was_in_front {
        app.shell("input keyevent KEYCODE_HOME")?;
    }
    Ok(seen)
}

/// Opens the party called `name` and presses Join. PS App stays in front, so
/// anything it asks can be answered on the phone.
fn join_with(name: &str, adb: impl FnMut(&[&str]) -> Result<String, String>) -> Result<(), String> {
    let mut app = App(adb);
    let inside = |screen: &str| parse(screen).is_some_and(|party| party.name == name);
    // "Join on this Device"; the same button starts a new party on an old one.
    let join = |node: &str| {
        attr(node, "resource-id") == "join-party-button" && attr(node, "content-desc").starts_with("Join")
    };
    let mut was_in = None;
    // PS App can leave a party's screen blank until it's started again.
    for restarted in [false, true] {
        if restarted {
            app.shell(&format!("am force-stop {PS_APP}"))?;
        }
        app.open()?;
        let (screen, open) = app.to_list()?;
        was_in = was_in.or(open);
        let (_, card) = app.walk(screen, |listed| listed.name == name)?;
        let card = card.ok_or("That party isn't in PS App's list any more. Press Find parties again.")?;
        app.tap(card)?;
        // It shows a blank screen while it fetches a party.
        let screen = app.wait_for(|screen| inside(screen) || find(screen, join).is_some())?;
        if inside(&screen) {
            return Ok(());
        }
        if let Some(button) = find(&screen, join) {
            app.tap(button)?;
            if inside(&app.wait_for(inside)?) {
                return Ok(());
            }
        }
    }
    let still = was_in.map_or(String::new(), |open| format!(" You were in {open}."));
    Err(format!("PS App didn't join by itself. Finish it on your phone.{still}"))
}

/// Every party PS App lists. Takes a few seconds for each.
pub fn list(serial: &str) -> Result<Vec<Listed>, String> {
    list_with(|args| adb::run(Some(serial), args))
}

pub fn join(serial: &str, name: &str) -> Result<(), String> {
    join_with(name, |args| adb::run(Some(serial), args))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: &str = r#"<?xml version='1.0'?><hierarchy>
<node text="" resource-id="party-room" content-desc="" />
<node text="Sam &amp; Co&apos;s Party" resource-id="user-strand-description" content-desc="" />
<node text="In party (2/16)" resource-id="section-header-title" content-desc="" />
<node text="" resource-id="party-room-list-item-Sam_01" content-desc="Sam_01, Online">
<node text="Sam_01" resource-id="title" content-desc="" />
<node text="Owner" resource-id="tag-label-text" content-desc="" /></node>
<node text="" resource-id="party-room-list-item-Kit K" content-desc="Kit K, Online">
<node text="Kit K" resource-id="title" content-desc="" /></node>
<node text="" resource-id="party-room-leave-button" content-desc="Leave Party" />
</hierarchy>"#;

    #[test]
    fn reads_the_name_the_count_and_the_players() {
        let player = |name: &str, owner| Player { name: name.to_owned(), owner };
        assert_eq!(
            parse(SCREEN),
            Some(Party {
                name: "Sam & Co's Party".to_owned(),
                count: "2/16".to_owned(),
                players: vec![player("Sam_01", true), player("Kit K", false)],
            })
        );
    }

    /// A stand-in for PS App: the party you're in, or the list of parties,
    /// which shows one card at a time. Joining takes a tap on a Join button.
    struct Fake {
        screen: &'static str,
        page: usize,
        inside: &'static str,
        ran: Vec<String>,
        front: bool,
        /// Screen reads that fail first, as while PS App is still drawing.
        busy: usize,
        /// Reads of the other party's screen while it's still blank.
        loading: usize,
        /// PS App shows nothing for a party until it's closed and opened again.
        stuck: bool,
    }

    const CARDS: [(&str, &str); 2] = [("Mine", "You"), ("Theirs &amp; co", "Sam_01")];

    impl Fake {
        fn new(screen: &'static str) -> Self {
            Fake { screen, page: 0, inside: "Mine", ran: Vec::new(), front: false, busy: 0, loading: 0, stuck: false }
        }

        fn run(&mut self, args: &[&str]) -> Result<String, String> {
            let command = args.join(" ");
            self.ran.push(command.clone());
            if command.contains("mCurrentFocus") {
                return Ok(if self.front { "com.scee.psxandroid" } else { "launcher" }.into());
            }
            if command.contains("am force-stop") {
                (self.screen, self.stuck) = ("list", false);
                self.page = 0;
            } else if command.contains("KEYCODE_BACK") && (self.screen == "room" || self.screen == "preview") {
                self.screen = "list";
            } else if command.contains("input swipe") {
                let x: Vec<i32> = command.split(' ').filter_map(|w| w.parse().ok()).collect();
                self.page = if x[0] > x[2] { (self.page + 1).min(CARDS.len() - 1) } else { self.page.saturating_sub(1) };
            } else if command.contains("input tap") {
                match (self.screen, command.ends_with("900 900")) {
                    ("list", _) if CARDS[self.page].0 == self.inside => self.screen = "room",
                    ("list", _) => self.screen = "preview",
                    ("preview", true) => (self.screen, self.inside) = ("room", "Theirs &amp; co"),
                    _ => {}
                }
            } else if command.contains("uiautomator") {
                if self.busy > 0 {
                    self.busy -= 1;
                    return Ok("ERROR: could not get idle state.".into());
                }
                return Ok(match self.screen {
                    "room" => format!(
                        r#"<node resource-id="party-room" /><node text="{}" resource-id="user-strand-description" /><node text="In party (1/16)" resource-id="section-header-title" />"#,
                        self.inside
                    ),
                    "list" => {
                        let (name, members) = CARDS[self.page];
                        format!(
                            r#"<node resource-id="parties-section-header" bounds="[0,400][1080,490]" /><node resource-id="party-strand-item" bounds="[80,500][1000,800]" /><node text="{name}" resource-id="party-strand-item-title" bounds="[270,570][600,630]" /><node text="{members}" resource-id="party-strand-item-member" /><node resource-id="party-strand-item" bounds="[1040,500][1080,800]" />"#
                        )
                    }
                    "preview" if self.stuck => r#"<node resource-id="party-screen" />"#.into(),
                    "preview" if self.loading > 0 => {
                        self.loading -= 1;
                        r#"<node resource-id="party-screen" bounds="[0,0][1080,2298]" />"#.into()
                    }
                    "preview" => r#"<node resource-id="party-screen" /><node resource-id="party-detail" /><node text="Theirs &amp; co" resource-id="user-strand-description" /><node text="In party (1/16)" resource-id="section-header-title" /><node content-desc="Join on this Device" resource-id="join-party-button" bounds="[850,850][950,950]" />"#.into(),
                    _ => return Err("locked".into()),
                });
            }
            Ok(String::new())
        }
    }

    fn listed(name: &str, members: &str) -> Listed {
        Listed { name: name.to_owned(), members: members.to_owned() }
    }

    #[test]
    fn lists_every_party_and_puts_the_phone_back() {
        let mut phone = Fake::new("room");
        let found = list_with(|args| phone.run(args));
        assert_eq!(found, Ok(vec![listed("Mine", "You"), listed("Theirs & co", "Sam_01")]));
        assert_eq!(phone.screen, "room", "back in your own party");
        assert_eq!(phone.ran.last().unwrap(), "shell input keyevent KEYCODE_HOME");
    }

    #[test]
    fn ps_app_stays_in_front_if_it_was() {
        let mut phone = Fake::new("list");
        phone.front = true;
        list_with(|args| phone.run(args)).unwrap();
        assert!(!phone.ran.iter().any(|c| c.contains("KEYCODE_HOME")));
        assert!(!phone.ran.iter().any(|c| c.contains("input tap")), "no party was opened");
    }

    #[test]
    fn joins_the_party_you_picked() {
        let mut phone = Fake::new("list");
        assert_eq!(join_with("Theirs & co", |args| phone.run(args)), Ok(()));
        assert_eq!(phone.inside, "Theirs &amp; co");
    }

    #[test]
    fn waits_for_the_partys_screen_to_load() {
        let mut phone = Fake::new("list");
        phone.loading = 4;
        assert_eq!(join_with("Theirs & co", |args| phone.run(args)), Ok(()));
    }

    #[test]
    fn a_blank_party_screen_restarts_ps_app_once() {
        let mut phone = Fake::new("list");
        phone.stuck = true;
        assert_eq!(join_with("Theirs & co", |args| phone.run(args)), Ok(()));
        assert_eq!(phone.ran.iter().filter(|c| c.contains("am force-stop")).count(), 1);
    }

    #[test]
    fn a_party_that_has_gone_is_not_tapped() {
        let mut phone = Fake::new("list");
        assert!(join_with("Gone", |args| phone.run(args)).is_err());
        assert!(!phone.ran.iter().any(|c| c.contains("input tap")));
    }

    #[test]
    fn a_locked_phone_says_so() {
        let mut phone = Fake::new("locked");
        assert_eq!(list_with(|args| phone.run(args)), Err(UNLOCK.to_owned()));
    }

    #[test]
    fn a_screen_still_being_drawn_is_read_again() {
        let mut phone = Fake::new("list");
        phone.busy = 2;
        assert_eq!(list_with(|args| phone.run(args)).map(|l| l.len()), Ok(2));
    }

    #[test]
    fn a_party_you_are_only_looking_at_is_not_yours() {
        let mut phone = Fake::new("preview");
        assert_eq!(parse(&phone.run(&["exec-out", "uiautomator"]).unwrap()), None);
    }

    #[test]
    fn leaves_a_partys_preview_to_get_to_the_list() {
        let mut phone = Fake::new("preview");
        assert_eq!(list_with(|args| phone.run(args)).map(|l| l.len()), Ok(2));
    }

    #[test]
    fn a_player_ps_app_wont_name_shows_as_it_does_there() {
        let screen = r#"<node resource-id="party-room" /><node text="Test" resource-id="user-strand-description" /><node text="In party (1/16)" resource-id="section-header-title" /><node resource-id="party-room-list-item-null" /><node text="Anonymous Player" resource-id="title" />"#;
        assert_eq!(parse(screen).unwrap().players[0].name, "Anonymous Player");
    }

    #[test]
    fn android_says_when_no_call_is_on() {
        assert!(no_call("- Actual mode = MODE_NORMAL\n"));
        assert!(!no_call("- Actual mode = MODE_IN_COMMUNICATION\n"));
        assert!(!no_call(""), "a phone that says nothing hasn't left");
    }

    #[test]
    fn any_other_screen_is_not_a_party() {
        assert_eq!(parse(""), None);
        assert_eq!(parse(r#"<node text="Friends" resource-id="section-header-title" />"#), None);
    }
}
