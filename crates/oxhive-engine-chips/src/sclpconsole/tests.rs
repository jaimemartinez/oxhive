// Own
use super::*;

#[test]
fn they_keep_the_laws() {
    trial::laws::<Console<false>>(&true);
    trial::laws::<Console<true>>(&true);
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Console<false>>(&true, &[include_str!("states/1.hex")]);
    trial::old_states::<Console<true>>(&true, &[include_str!("states/lines-1.hex")]);
}
