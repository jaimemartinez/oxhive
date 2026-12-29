# The map of the networks

Networks → Map shows what there is between a cable and a machine: the cards of each node, the networks that go by them and the machines on each network. It answers three questions: what fails now, what is left without network if something falls, and whether two machines see each other. It changes nothing by itself.

It is for a node with five machines and for thirty-two nodes with two thousand. So it is never one drawing with everything.

## What is seen

**A summary first.** Nodes and networks, each with its counts and its faults. Its size depends on how many groups there are, and not on how many machines. If everything fits in the window, nothing is put together and each card and machine is seen from the beginning. What decides it is the room that there is, and once it has put things together it only takes them apart when they fit with a fifth to spare, so that one machine more or less does not turn the page over.

With more nodes than fit, those with a fault are seen one by one and the others together. With more networks than fit, they are together by what they are. A group that is closed says which faults it has inside, and each one is a link to its place.

**Then, one path.** Pressing a node, a card, a network, a machine or a tunnel leaves only what goes by it, both ways. The line above says where one is and goes back. Each path has its own address, such as `#/networks/map/network/lan~20`, that can be sent to another person: what they see depends on their own permissions.

A network that is on several nodes is drawn once, with its nodes beside it. A tunnel between two nodes is only named when it fails.

With many machines on a network, those with a fault are seen, and the rest counted and put together by node, tag or network; each group opens.

**As a list.** The same pieces, one below another, with what each one is joined to. It is what a phone shows, what appears with very large letters, and what "See as a list" gives to anybody. In the drawing, each piece also says to a screen reader what it is, how it is and what it is joined to; Tab goes over them and the arrows go to the one beside.

## If it fails

The page counts it from how things are at that moment:

- A card in a group takes nothing away while another card of the group works.
- A machine with another card on a network that goes on has another way. A way that is already cut is not another way.
- If a card falls, the machines on its networks still reach those on the same node, and it says so: they are not left without network.
- If a network falls, it falls on all the nodes.
- If a node falls, it says how many machines stop, and how many high availability starts elsewhere.
- Of a card that has no link, it says who has already lost something.

What it cannot know, it takes this way:

- NAT and the networks between nodes go out by the card that has the default route of the node.
- Two networks with the same name and the same VLAN on two nodes are the same one. Whether the switch really joins them is not known.
- For a bridge that was made outside Oxhive, what is under it is read from the node. If that cannot be read, nothing is said to fall.
- Whether the switch, the router or the cable on the other side have another way is not known.

## Do these two see each other

It is the same answer as in [the way between two](NETWORKS.md), from `POST /networks/follow`, drawn: by which network it goes, and which rule lets it pass or stops it. The map judges nothing by itself. A machine of another node is asked for by its address.

## Moving a card to another network

"Move a card…" in the path of a machine, or dropping the machine on a network with the mouse. Both only open the usual settings of the machine, with the other network already chosen, and above it what it means: its address, the rules that name it, what is cut and when. Nothing changes until those settings are saved, and that is the same request as always, with its permission and its checks.

## Who speaks with whom

Off at first. It draws what `GET /networks/talks` counts between the machines in sight, while it is on. It has the limits of that count: only what the rules let through, and nothing from before.

## Who sees what

The map tells nobody more than the lists do. Whoever sees the whole node gets all of it. Whoever sees some machines gets those, the names of the networks where these have a card and those that they may use: no cards of the node, no other counts, and nothing that says that there is more. The node decides it, and the page only draws what comes.

"Save as SVG" keeps what is in sight, without its links nor its hidden descriptions.

## The interface

Both are in [the API](API.md), and each node answers only for itself. The page asks all of them and joins the answers.

`GET /networks/map` is the summary of a node. It has no list of machines, only how many there are on each set of networks (`ways`): that is enough to count exactly who has another way.

| Field | What it is |
| --- | --- |
| `state` | `ok`, `absent` if the node has no network module or it is stopped (a fault of the node if a machine there is on one of its networks), `error` with its `message` |
| `pieces` | Cards and groups of cards: `link`, `speed`, `in` which group, `mode`, `problems`. Only for whoever sees the whole node, as `out` and `bridges` |
| `out` | The cards by which the node itself goes out |
| `bridges` | Those made outside Oxhive that some machine uses, and what they go out by |
| `networks` | Those on this node, with `kind`, `vlan`, the card they go `over`, how many `nodes`, `tags` with their counts, `services`, `exits` and `problems` |
| `ways` | `on` which networks, how many `machines`, how many `running`, `protected` by high availability and with `faults` |
| `faults` | Each one in its place: `what` (`card`, `group`, `network`, `tunnel`, `service`, `machine` or `node`), `name` and `text`. At most 50, and `more_faults` counts the rest |

`GET /networks/map/machines` gives the machines and containers, those with a fault first, 200 at most each time: `on` (`net:NAME`, `bridge:NAME`, `nat` or `none`, with commas), `q`, `tag`, `id`, `faults`, `from` and `limit`. `total` counts what fits what was asked.

A node of an earlier version does not have them: the map says so in that node, and draws the others. A node that does not answer is a fault of its own.

## How it is made

`src/net_map.rs` puts together what the node already knows. In the page, `paths.js` works out what goes by what and what falls, `drawing.js` gives each piece its place, and `map.js` is the page. The first two do not know of the browser, and `tests/tools/map.mjs` tries them alone.

The places come from the kind and the name of each thing and never from its state, so the drawing is the same each time. Each network has one lane between the columns, as a wire in a cabinet, and lines are never aslant nor behind a piece.

`packaging/trial/map.mjs` looks at it in a browser with three sizes: 1 node, 3 networks and 5 machines; 8, 40 and 300; 32, 200 and 2,000. For each one: that the summary fits in 1280 × 800, that a fault is in sight and one press from its place, that it is drawn in less than 100 ms and each movement takes less than 16, on a phone, in the dark and with letters twice as large.
