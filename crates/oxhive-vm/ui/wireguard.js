// The keys of a device, made here so that the private one never leaves this browser, and the file
// that WireGuard reads.

const P = 2n ** 255n - 19n;
const mod = (n) => ((n % P) + P) % P;
const number = (b) => b.reduceRight((n, x) => (n << 8n) | BigInt(x), 0n);
const bytes = (n) => Uint8Array.from({ length: 32 }, (_, i) => Number((n >> BigInt(8 * i)) & 255n));
function power(n, e) {
  let r = 1n;
  for (let b = mod(n); e; e >>= 1n, b = (b * b) % P) if (e & 1n) r = (r * b) % P;
  return r;
}

/** X25519, as in RFC 7748. The browsers have it too, but not when the page came without HTTPS. */
export function x25519(secret, point = Uint8Array.of(9, ...new Uint8Array(31))) {
  const k = [...secret], u = [...point];
  k[0] &= 248; k[31] = (k[31] & 127) | 64; u[31] &= 127;
  const s = number(k), x1 = number(u);
  let [x2, z2, x3, z3] = [1n, 0n, x1, 1n];
  for (let t = 254n; t >= 0n; t--) {
    const one = (s >> t) & 1n;
    if (one) [x2, x3, z2, z3] = [x3, x2, z3, z2];
    const a = x2 + z2, b = mod(x2 - z2), aa = (a * a) % P, bb = (b * b) % P, e = mod(aa - bb);
    const da = mod((x3 - z3) * a), cb = ((x3 + z3) * b) % P;
    x3 = (da + cb) ** 2n % P; z3 = mod(x1 * mod(da - cb) ** 2n);
    x2 = (aa * bb) % P; z2 = (e * (aa + 121665n * e)) % P;
    if (one) [x2, x3, z2, z3] = [x3, x2, z3, z2];
  }
  return bytes((x2 * power(z2, P - 2n)) % P);
}

const text = (b) => btoa(String.fromCharCode(...b));
/** { secret, key }, both as WireGuard writes them. */
export function newKeys() {
  const b = crypto.getRandomValues(new Uint8Array(32));
  b[0] &= 248; b[31] = (b[31] & 127) | 64;
  return { secret: text(b), key: text(x25519(b)) };
}

/** `d` is what the server gave for the device. Without a secret, a place to write it. */
export const fileFor = (d, secret) => `[Interface]
PrivateKey = ${secret ?? "WRITE_THE_PRIVATE_KEY_OF_THE_DEVICE_HERE"}
Address = ${d.address}/32
MTU = 1420

[Peer]
PublicKey = ${d.server}
Endpoint = ${d.endpoint}
AllowedIPs = ${[...new Set(Object.values(d.networks).flat())].join(", ")}
PersistentKeepalive = 25
`;
