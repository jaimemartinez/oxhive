// The pages there are, in the order of the menu. This is the only place to add one:
//   path   its address, after `#` and the node
//   label  its name in the menu; `tab`, if it is another, its name among the tabs of its entry
//   group  0 to 3: what goes together, separated by some space
//   under  the path of the entry where it is a tab; it has no entry of its own
//   needs  (N) who may see it, on that node; hiding is a courtesy, the server decides
//   make   (N) => { el, update, stop }: `update` is called on each refresh and touches only what changed
//   match  optional, a RegExp for addresses with something in them; `make` gets what it takes, after N
//   sign   optional, (N) => what a person has to know: null or { level: "bad"|"warn"|"note", title, detail, act }
//   load   optional, (N) => reads what `sign` needs and keeps it in N, each `every` seconds; it must not throw
//   find   other words for the search
//   acts   optional, (N) => what is done there, also from the search: [{ label, find, run }]

import { attempt, save } from "./lib.js";
import { can, everywhere } from "./users.js";
import { rolesPage } from "./access.js";
import { activityPage, taskPage } from "./activity.js";
import { advicePage, adviceSigns, loadAdvice } from "./advice.js";
import { alertsPage } from "./alerts.js";
import { tell } from "./destinations.js";
import { auditPage } from "./audit.js";
import { balancePage, balanceSign, loadBalance } from "./balance.js";
import { backupsPage, copiesPage, editPolicy } from "./backups.js";
import { clusterPage, modulesPage } from "./cluster.js";
import { devicesPage } from "./devices.js";
import { drivesPage, driveSigns, loadDrives } from "./drives.js";
import { haPage, haSign, loadHa } from "./ha.js";
import { isosPage } from "./images.js";
import { loadSetup, setupPage, setupSigns } from "./setup.js";
import { loadUpdates, updateSigns, updatesPage } from "./updates.js";
import { upsPage } from "./ups.js";
import { logsPage } from "./logs.js";
import { filesPage } from "./files.js";
import { looksPage } from "./looks.js";
import { screenPage } from "./machine.js";
import { containerImagesPage, containerPage, containerSigns } from "./containers.js";
import { nameOf } from "./machines.js";
import { mapPage } from "./map.js";
import { editPage } from "./editor.js";
import { nodesPage, pair } from "./migrate.js";
import { fleet } from "./nodes.js";
import { crossingSign, loadCrossing, networksPage } from "./networks.js";
import { certificatePage } from "./certificate.js";
import { devicesPage as vpnPage } from "./vpn.js";
import { directoryPage } from "./directory.js";
import { companyPage } from "./oidc.js";
import { overviewPage } from "./overview.js";
import { powerActions } from "./power.js";
import { loadRequests, requestSigns, requestsPage } from "./requests.js";
import { scheduledPage } from "./scheduled.js";
import { sitesPage } from "./sites.js";
import { addLocation, storagePage } from "./storage.js";
import { importsPage } from "./templates.js";
import { accountPage, usersPage } from "./users.js";

const all = () => everywhere(), admin = () => everywhere("administrator"), may = (what) => () => everywhere("administrator", what), anyone = () => true;
/** What only an administrator does. */
const acts = (what, ...list) => () => (everywhere("administrator", what) ? list : []);
/** Only about the node that serves this page. */
const here = (test) => (N) => !N.base && test();
/** Of two ways to see the same, the entry of the menu leads to the one that was used last. */
const kept = (path, page) => { save("tab /networks", path); return page; };

export const PAGES = [
  { path: "/", label: "Overview", icon: "list", group: 0, needs: here(anyone), fleet: true, make: () => overviewPage(), find: "home start machines problems" },
  { path: "/requests", label: "Catalogue", under: "/", needs: here(() => can("operator", "vm-ask") || can("administrator", "vm-approve")), make: requestsPage, load: loadRequests, every: 60, sign: requestSigns, find: "self service request ask approve project machine offer template end longer extend lease" },
  { path: "/scheduled", label: "Rules", under: "/", needs: () => can("operator", "vm-power"), make: scheduledPage, find: "scheduled rules events reactions when alert tell message schedule calendar hours automatic power on off restart office cron" },

  { path: "/storage", label: "Storage", icon: "disk", group: 1, needs: all, make: storagePage, find: "disks datastore location nfs lvm zfs space replicated copies nodes",
    acts: (N) => acts("storage-manage", { label: "Add a storage location…", find: "disk folder nfs", run: () => attempt(addLocation(N)) })() },
  { path: "/drives", label: "Drives", under: "/storage", needs: all, make: drivesPage, sign: driveSigns, load: loadDrives, every: 120, find: "smart nvme ssd hard disk health failing temperature mirror raid replace second" },
  { path: "/networks", label: "Networks", icon: "network", group: 1, needs: all, make: (N) => kept("/networks", networksPage(N)), sign: crossingSign, load: loadCrossing, every: 60, find: "firewall vlan bridge rules groups switch" },
  { path: "/networks/map", match: /^\/networks\/map(?:\/([^?]*))?(?:\?(.*))?$/, label: "Map", under: "/networks", needs: anyone, fleet: true, make: (N, key, query) => kept("/networks/map", key === "edit" ? editPage(N, key, query) : mapPage(N, key, query)), find: "topology diagram draw edit connect drawing cable card path depends sees" },
  { path: "/isos", label: "Images", tab: "Installation discs", icon: "iso", group: 1, needs: anyone, make: isosPage, find: "iso upload cd dvd" },
  { path: "/containers/images", label: "Container images", under: "/isos", needs: (N) => all() && N.containers.state !== "absent", make: containerImagesPage, find: "docker oci registry volumes" },
  { path: "/containers", match: /^\/containers\/(\d+)$/, label: "Container", under: "/", hidden: true, needs: anyone, make: containerPage, sign: containerSigns },
  { path: "/imports", label: "Import", tab: "Disk images", under: "/isos", needs: may("images-manage"), make: importsPage, find: "ova vmdk qcow2 vhd vmware import upload" },

  { path: "/backups", label: "Backups", icon: "past", group: 2, needs: anyone, make: (N) => backupsPage(N, (id) => nameOf(id, N)), find: "restore copy schedule encryption",
    acts: (N) => acts("backups-manage", { label: "Automatic backups…", find: "schedule keep policy", run: () => editPolicy(N) })() },
  { path: "/backups/copy", label: "Second copy", under: "/backups", hidden: true, needs: all, make: copiesPage },
  { path: "/backups/sites", label: "Other sites", under: "/backups", needs: here(admin), make: sitesPage, find: "disaster recovery plan rehearsal failover replica site" },
  { path: "/backups/files", match: /^\/backups\/([\w.-]+)\/files$/, label: "Files", under: "/backups", hidden: true, needs: () => can("operator", "vm-files"), make: filesPage },
  { path: "/backups/signs", match: /^\/backups\/signs\/(\d+)$/, label: "Signs of an attack", under: "/backups", hidden: true, needs: () => can("operator", "vm-backup"), make: (N, id) => looksPage(N, Number(id)) },
  { path: "/availability", label: "Availability", icon: "shield", group: 2, needs: all, make: haPage, sign: (N) => haSign(N), load: loadHa, every: 20, find: "high availability ha failover maintenance protect" },
  { path: "/alerts", label: "Alerts", icon: "alert", group: 2, needs: all, make: alertsPage, find: "notifications mail webhook silence",
    acts: (N) => acts(undefined, { label: "Send alerts to somebody…", find: "webhook mail email destination slack mattermost discord teams telegram ntfy gotify phone chat", run: () => attempt(tell(N)) })() },
  // It was called Activity, and somebody may have kept its address.
  { path: "/tasks", match: /^\/activity$/, label: "Tasks", icon: "tasks", group: 2, needs: here(anyone), fleet: true, make: () => activityPage(), find: "activity jobs progress running failed log what happened last night" },
  { path: "/tasks/of", match: /^\/tasks\/(\d+)$/, label: "Task", under: "/tasks", hidden: true, needs: anyone, fleet: true, make: (N, id) => taskPage(N, Number(id)) },

  { path: "/nodes", label: "Nodes", icon: "node", group: 3, needs: here(all), fleet: true, make: nodesPage, find: "pair servers hosts",
    acts: acts(undefined, { label: "Pair with a node…", find: "add server host", run: () => pair() }) },
  { path: "/advice", label: "Capacity", under: "/nodes", needs: all, make: advicePage, sign: adviceSigns, load: loadAdvice, every: 60, find: "advice forecast waste what if costs" },
  { path: "/placement", label: "Placement", under: "/nodes", needs: all, make: balancePage, sign: balanceSign, load: loadBalance, every: 60, find: "rules together apart affinity balance move load" },
  { path: "/cluster", label: "Cluster", under: "/nodes", needs: all, make: clusterPage, find: "quorum maintenance leader" },
  { path: "/modules", label: "Services", under: "/nodes", needs: all, make: modulesPage, find: "modules supervisor processes" },
  { path: "/devices", label: "Devices", under: "/nodes", needs: may("devices-use"), make: devicesPage, find: "usb passthrough stick key printer serial port hardware" },
  { path: "/setup", label: "How it should be", under: "/nodes", needs: admin, make: setupPage, load: loadSetup, every: 300, sign: setupSigns, find: "drift hardening ssh ntp time dns ksm security configuration system repair",
    acts: (N) => powerActions(N).map((a) => ({ ...a, find: "reboot shut down power off poweroff host server everything" })) },
  { path: "/ups", label: "UPS", under: "/nodes", needs: admin, make: upsPage, find: "battery power cut current nut shutdown apc eaton" },
  { path: "/updates", label: "Updates", under: "/nodes", needs: admin, make: updatesPage, load: loadUpdates, every: 60, sign: updateSigns, find: "version upgrade package return" },
  { path: "/logs", label: "Logs", under: "/nodes", needs: may("logs-view"), make: (N) => logsPage(N), find: "messages errors journal report support" },
  { path: "/logs/of", match: /^\/logs\/([a-z0-9_-]+)$/, label: "Logs", under: "/nodes", hidden: true, needs: may("logs-view"), make: logsPage },
  { path: "/certificate", label: "Certificate", under: "/nodes", needs: admin, make: certificatePage, find: "https tls ssl acme authority renew" },
  { path: "/users", label: "Users", icon: "user", group: 3, needs: here(admin), fleet: true, make: usersPage, find: "people roles access permissions" },
  { path: "/users/roles", label: "Roles and groups", under: "/users", needs: here(admin), fleet: true, make: rolesPage, find: "permissions tags why access teams" },
  { path: "/users/company", label: "Company account", under: "/users", needs: here(admin), fleet: true, make: companyPage, find: "sso oidc single sign-on" },
  { path: "/users/directory", label: "Directory", under: "/users", needs: here(admin), fleet: true, make: directoryPage, find: "ldap active directory ad domain" },
  { path: "/users/vpn", label: "Remote access", under: "/users", needs: here(admin), fleet: true, make: vpnPage, find: "vpn wireguard phone laptop devices" },
  { path: "/audit", label: "Audit", under: "/users", needs: may("audit-view"), make: auditPage, find: "log who did history" },

  { path: "/screen", match: /^\/screen\/(\d+)$/, label: "Screen", hidden: true, needs: () => can("operator", "vm-console"), make: screenPage },
  { path: "/account", label: "My account", needs: here(anyone), fleet: true, make: accountPage, find: "password second factor api tokens" },
];
export const pageAt = (path) => PAGES.find((p) => p.path === path);
/** The page of an address, with what its `match` took from it. */
export function pageFor(path) {
  const exact = pageAt(path);
  if (exact) return { page: exact, args: [] };
  for (const page of PAGES) { const m = page.match?.exec(path); if (m) return { page, args: m.slice(1) }; }
  return {};
}
export const entries = () => PAGES.filter((p) => p.group !== undefined);
/** An entry and its tabs. */
export const family = (p) => { const root = p.under ?? p.path; return PAGES.filter((x) => (x.path === root || x.under === root) && !x.hidden); };
