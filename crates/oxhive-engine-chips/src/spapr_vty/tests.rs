// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<SpaprVty>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<SpaprVty>(&(), &[include_str!("states/1.hex")]);
}

/// What came out, and who listens, for how many.
#[derive(Clone, Default)]
struct End(Arc<Mutex<Seen>>);
type Seen = (Vec<u8>, Option<(Token, u16)>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut e = self.0.lock().unwrap();
        match what {
            Request::Send(letters) => {
                e.0.extend(letters.as_slice());
                Some(Answer::Done)
            }
            Request::Listen { most } => {
                e.1 = Some((token, most));
                None
            }
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        let mut e = self.0.lock().unwrap();
        if e.1.is_some_and(|(t, _)| t == token) {
            e.1 = None;
        }
    }
}

struct Count(Mutex<u32>);
impl Sink for Count {
    fn line(&self, _: u16, high: bool) {
        *self.0.lock().unwrap() += u32::from(high);
    }
}

#[test]
fn what_comes_and_what_goes() {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("vty", Made::of::<SpaprVty>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space(4), 0)));
    let (end, count) = (End::default(), Arc::new(Count(Mutex::new(0))));
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(end.clone())
    });
    machine.watch_out(&slot, 0, 1, count.clone());
    machine.reset_all(Reset::On);
    let back = back.unwrap();
    let mut d = machine.door();
    let mut get = |at, len: usize| {
        let mut b = vec![0; len];
        d.read(Space(4), at, &mut b);
        b
    };
    let say = |text: &[u8]| {
        let (token, most) = end.0.lock().unwrap().1.take().unwrap();
        assert!(text.len() <= usize::from(most));
        back.answer(token, Answer::Letters(Letters::of(text)));
        machine.serve();
    };
    say(b"ab");
    say(b"cdefghijkl");
    assert_eq!((get(COUNT, 4), get(LETTERS, 8), get(LETTERS + 8, 8)), (vec![0, 0, 0, 12], b"abcdefgh".to_vec(), b"ijkl\0\0\0\0".to_vec()));
    // Only the first one is told.
    assert_eq!(*count.0.lock().unwrap(), 1);
    assert_eq!(end.0.lock().unwrap().1.unwrap().1, 4);
    let mut d = machine.door();
    d.write(Space(4), COUNT, &3u32.to_be_bytes());
    let mut b = [0; 8];
    d.read(Space(4), LETTERS, &mut b);
    assert_eq!(&b, b"defghijk");
    // More than there are is all of them.
    d.write(Space(4), COUNT, &u32::MAX.to_be_bytes());
    say(b"z");
    assert_eq!(*count.0.lock().unwrap(), 2);
    d.write(Space(4), LETTERS, b"hello wo");
    d.write(Space(4), LETTERS, b"r");
    machine.serve();
    assert_eq!(end.0.lock().unwrap().0, b"hello wor");
}
