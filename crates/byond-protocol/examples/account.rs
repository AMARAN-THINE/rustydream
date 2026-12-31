//! Log in with a made-up account and say what the server does: `account PORT [asks]`. No real account and no hub are involved;
//! the hub's address is a port where nobody listens. With `guest` instead, as a guest, to compare.
use byond_protocol::{account::Key, driver::GameSession, hub::Voucher, identity::Identity};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let at = format!("127.0.0.1:{}", a[0]).parse().unwrap();
    let file = std::env::temp_dir().join("made-up-account");
    let name = "Made Up Person";
    // As far as is known the proof begins with the name and a nought; the rest is ours and proves nothing.
    let proof: String = name.bytes().chain([0]).chain((0..12).map(|i| i * 19 + 7)).map(|b| format!("{b:02x}")).collect();
    byond_protocol::account::private(&file, &format!("name={name}\nproof={proof}\ninstall=262781\ninner=1badb002\n")).unwrap();
    let who = Identity::from_seed(5);
    let got = if a.get(1).is_some_and(|g| g == "guest") {
        GameSession::connect(at, b"")
    } else {
        GameSession::connect_account(at, &Voucher { key: Key::load(&file).unwrap(), hub: "127.0.0.1:9".into() }, &who)
    };
    match got.and_then(|mut g| g.ready().map(|w| (format!("{w:?}"), g.sess.closed))) {
        Ok((world, closed)) => println!("in; closed: {closed}; {}", world.chars().take(300).collect::<String>()),
        Err(e) => println!("not in: {e}"),
    }
}
