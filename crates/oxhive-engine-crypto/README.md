# oxhive-engine-crypto

Who ciphers for a guest that has the card for it. What the guest sees is in [oxhive-engine-virtio](../oxhive-engine-virtio) (`crypto`), which only carries its requests here.

| File | What it has |
| --- | --- |
| `cipher.rs` | AES in ECB, CBC, CTR and XTS, and 3DES in the first three, with the crates of RustCrypto |
| `rsa.rs` | RSA of AWS-LC, without padding or with that of PKCS#1. The only file with `unsafe` |
| `keeper.rs` | The requests and the sessions, up to 256 |
| `pace.rs` | How many operations and bytes there may be in a second |
| `end.rs` | The thread that does it |

- A guest only has what it made: its sessions go when it begins again, and no number of a session comes twice.
- Keys and what is deciphered are wiped when they are let go of, and are never in the state of a machine. While a guest has a session it cannot be moved.
- A length of the guest is compared with its limit, and with what the request really has, before any memory is asked for.

## Different from the original on purpose

- The configuration says all the ciphers that there are, and no service that there is not.
- A session made to encrypt does not decrypt, nor the other way around.
- An RSA key has at most 8192 bits: with a longer one a few bytes of a guest would keep a processor busy for seconds.
