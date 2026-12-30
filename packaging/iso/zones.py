"""The time zones: finding one by a city or a country, and what hour it is there.

The list and the hours are those of the system (tzdata). Here are only the names that it does not have: how some cities
are written, their names in Spanish, and large cities that share the hour of another."""
import datetime, json, sys, unicodedata, zoneinfo

HERE = "/usr/share/zoneinfo"
UTC = "UTC"
# So many fit under the search.
MOST = 4

# With a keyboard of a single hour there is no doubt. One that is only the usual one of the language says nothing.
ONLY = {"gb": "Europe/London", "de": "Europe/Berlin", "it": "Europe/Rome"}
LIKELY = {
    "us": ["America/New_York", "America/Chicago", "America/Los_Angeles"], "es": ["Europe/Madrid", "Atlantic/Canary"], "pt": ["Europe/Lisbon", "Atlantic/Azores"],
    "latam": ["America/Mexico_City", "America/Bogota", "America/Argentina/Buenos_Aires"], "fr": ["Europe/Paris", "America/Martinique", "Indian/Reunion"], "br": ["America/Sao_Paulo", "America/Manaus"],
}

# As they are written there.
WRITTEN = {
    "America/Bogota": "Bogotá", "America/Sao_Paulo": "São Paulo", "America/Asuncion": "Asunción", "America/Cancun": "Cancún", "America/Merida": "Mérida", "America/Panama": "Panamá", "America/Mazatlan": "Mazatlán",
    "America/Argentina/Cordoba": "Córdoba", "America/Argentina/Tucuman": "Tucumán", "America/Belem": "Belém", "America/Cuiaba": "Cuiabá", "America/Maceio": "Maceió", "America/Santarem": "Santarém",
    "America/Bahia_Banderas": "Bahía de Banderas", "America/Ciudad_Juarez": "Ciudad Juárez", "Europe/Zurich": "Zürich", "Indian/Reunion": "Réunion", "Atlantic/Canary": "Canary Islands", "Pacific/Galapagos": "Galápagos",
    "Pacific/Easter": "Easter Island", "Asia/Kolkata": "Kolkata", "America/Port-au-Prince": "Port-au-Prince",
}
SPANISH = {
    "Europe/London": "Londres", "Europe/Berlin": "Berlín", "Europe/Rome": "Roma", "Europe/Paris": "París", "Europe/Lisbon": "Lisboa", "Europe/Brussels": "Bruselas", "Europe/Copenhagen": "Copenhague", "Europe/Stockholm": "Estocolmo",
    "Europe/Vienna": "Viena", "Europe/Zurich": "Zúrich", "Europe/Warsaw": "Varsovia", "Europe/Prague": "Praga", "Europe/Athens": "Atenas", "Europe/Moscow": "Moscú", "Europe/Istanbul": "Estambul", "Europe/Dublin": "Dublín",
    "Europe/Bucharest": "Bucarest", "Europe/Belgrade": "Belgrado", "Europe/Sofia": "Sofía", "Europe/Luxembourg": "Luxemburgo", "Europe/Kyiv": "Kiev", "America/New_York": "Nueva York", "America/Los_Angeles": "Los Angeles",
    "America/Mexico_City": "Ciudad de México", "America/Havana": "La Habana", "America/Puerto_Rico": "Puerto Rico", "America/Martinique": "Martinica", "America/Guadeloupe": "Guadalupe", "America/Cayenne": "Cayena",
    "Atlantic/Canary": "Islas Canarias", "Atlantic/Azores": "Azores", "Indian/Reunion": "Reunión", "Pacific/Easter": "Isla de Pascua", "Africa/Cairo": "El Cairo", "Africa/Algiers": "Argel", "Africa/Tunis": "Túnez",
    "Africa/Johannesburg": "Johannesburgo", "Africa/El_Aaiun": "El Aaiún", "Asia/Tokyo": "Tokio", "Asia/Seoul": "Seúl", "Asia/Shanghai": "Shanghái", "Asia/Singapore": "Singapur", "Asia/Kolkata": "Calcuta", "Asia/Jerusalem": "Jerusalén",
    "Asia/Dubai": "Dubái", "Asia/Riyadh": "Riad", "Asia/Damascus": "Damasco", "Asia/Tehran": "Teherán", "Asia/Baghdad": "Bagdad", "Asia/Kathmandu": "Katmandú", "Australia/Sydney": "Sídney",
}
# Large cities with the hour of another. One that is in two countries is in both.
SAME_HOUR = {
    "Europe/Madrid": ["Barcelona", "Valencia", "Sevilla", "Seville", "Zaragoza", "Málaga", "Bilbao", "Murcia", "Alicante", "Granada", "Valladolid", "Vigo", "Palma de Mallorca", "Guadalajara", "Córdoba", "La Coruña", "A Coruña"],
    "Atlantic/Canary": ["Las Palmas", "Tenerife", "Lanzarote", "Fuerteventura"], "Atlantic/Azores": ["Ponta Delgada"],
    "Europe/Lisbon": ["Porto", "Oporto", "Braga", "Coimbra", "Lisboa"], "Europe/Paris": ["Lyon", "Marseille", "Marsella", "Toulouse", "Nice", "Nantes", "Bordeaux", "Burdeos", "Lille", "Strasbourg", "Estrasburgo"],
    "Europe/Berlin": ["Munich", "München", "Múnich", "Hamburg", "Hamburgo", "Frankfurt", "Köln", "Cologne", "Colonia", "Stuttgart", "Düsseldorf", "Leipzig", "Dresden", "Nürnberg", "Nuremberg", "Hannover", "Bremen"],
    "Europe/Rome": ["Milano", "Milan", "Milán", "Napoli", "Naples", "Nápoles", "Torino", "Turin", "Turín", "Firenze", "Florence", "Florencia", "Venezia", "Venice", "Venecia", "Bologna", "Bolonia", "Genova", "Génova", "Palermo"],
    "Europe/London": ["Manchester", "Birmingham", "Edinburgh", "Edimburgo", "Glasgow", "Liverpool", "Leeds", "Bristol", "Cardiff", "Belfast"], "Europe/Dublin": ["Cork"], "Europe/Zurich": ["Geneva", "Genève", "Ginebra", "Basel", "Basilea", "Bern", "Berna"],
    "Europe/Brussels": ["Antwerp", "Amberes", "Gent", "Gante"], "Europe/Amsterdam": ["Rotterdam", "The Hague", "La Haya", "Utrecht", "Eindhoven"], "Europe/Warsaw": ["Kraków", "Cracovia", "Gdańsk", "Wrocław"], "Europe/Vienna": ["Wien", "Graz", "Salzburg"],
    "Europe/Moscow": ["Saint Petersburg", "San Petersburgo"], "Europe/Istanbul": ["Ankara", "Izmir"], "Europe/Stockholm": ["Gothenburg", "Göteborg", "Malmö"],
    "America/Bogota": ["Medellín", "Cali", "Barranquilla", "Cartagena", "Bucaramanga", "Pereira", "Cúcuta", "Santa Marta", "Manizales"], "America/Lima": ["Arequipa", "Trujillo", "Cusco"], "America/Guayaquil": ["Quito", "Cuenca"],
    "America/Caracas": ["Maracaibo", "Valencia", "Barquisimeto"], "America/Santiago": ["Valparaíso", "Concepción", "Antofagasta"], "America/La_Paz": ["Santa Cruz de la Sierra", "Cochabamba", "Sucre"],
    "America/Argentina/Buenos_Aires": ["La Plata", "Mar del Plata"], "America/Argentina/Cordoba": ["Rosario", "Santa Fe"], "America/Santo_Domingo": ["Punta Cana"], "America/Puerto_Rico": ["San Juan"], "America/Guatemala": ["Ciudad de Guatemala"],
    "America/Tegucigalpa": ["San Pedro Sula"], "America/Costa_Rica": ["San José"], "America/Mexico_City": ["Guadalajara", "Puebla", "León", "Querétaro", "Toluca", "Veracruz", "Acapulco"], "America/Merida": ["Campeche"], "America/Tijuana": ["Mexicali"],
    "America/Sao_Paulo": ["Rio de Janeiro", "Río de Janeiro", "Brasília", "Belo Horizonte", "Curitiba", "Porto Alegre", "Campinas", "Florianópolis"],
    "America/New_York": ["Washington", "Boston", "Miami", "Atlanta", "Philadelphia", "Filadelfia", "Orlando", "Charlotte"], "America/Chicago": ["Houston", "Dallas", "Austin", "San Antonio", "New Orleans", "Nueva Orleans", "Minneapolis", "Nashville"],
    "America/Denver": ["Salt Lake City", "Albuquerque", "El Paso"], "America/Los_Angeles": ["San Francisco", "San Diego", "Seattle", "Las Vegas", "Portland", "San José", "San Jose"], "America/Toronto": ["Montréal", "Montreal", "Ottawa", "Québec"],
    "America/Edmonton": ["Calgary"], "Asia/Kolkata": ["Mumbai", "Bombay", "Delhi", "New Delhi", "Nueva Delhi", "Bangalore", "Bengaluru", "Chennai", "Hyderabad", "Pune", "Calcutta"], "Asia/Shanghai": ["Beijing", "Pekín", "Shenzhen", "Guangzhou", "Cantón"],
    "Asia/Tokyo": ["Osaka", "Kyoto", "Kioto", "Yokohama", "Nagoya"], "Asia/Seoul": ["Busan"], "Asia/Dubai": ["Abu Dhabi"], "Asia/Jerusalem": ["Tel Aviv", "Haifa"], "Asia/Ho_Chi_Minh": ["Saigon", "Hanoi"], "Asia/Karachi": ["Lahore", "Islamabad"],
    "Africa/Casablanca": ["Rabat", "Marrakech", "Marrakesh", "Tánger", "Tangier"], "Africa/Johannesburg": ["Cape Town", "Ciudad del Cabo", "Durban", "Pretoria"], "Africa/Lagos": ["Abuja"], "Australia/Sydney": ["Canberra"], "Pacific/Auckland": ["Wellington", "Christchurch"],
}
# In Spanish. In English they are in the system.
COUNTRIES = {
    "AD": "Andorra", "AE": "Emiratos Arabes Unidos", "AL": "Albania", "AO": "Angola", "AR": "Argentina", "AT": "Austria", "AU": "Australia", "BA": "Bosnia", "BE": "Bélgica", "BG": "Bulgaria", "BO": "Bolivia", "BR": "Brasil", "CA": "Canadá",
    "CH": "Suiza", "CL": "Chile", "CN": "China", "CO": "Colombia", "CR": "Costa Rica", "CU": "Cuba", "CY": "Chipre", "CZ": "República Checa", "DE": "Alemania", "DK": "Dinamarca", "DO": "República Dominicana", "DZ": "Argelia", "EC": "Ecuador",
    "EE": "Estonia", "EG": "Egipto", "ES": "España", "FI": "Finlandia", "FR": "Francia", "GB": "Reino Unido", "GQ": "Guinea Ecuatorial", "GR": "Grecia", "GT": "Guatemala", "HN": "Honduras", "HR": "Croacia", "HU": "Hungría", "ID": "Indonesia",
    "IE": "Irlanda", "IL": "Israel", "IN": "India", "IR": "Irán", "IS": "Islandia", "IT": "Italia", "JP": "Japón", "KE": "Kenia", "KR": "Corea del Sur", "LB": "Líbano", "LT": "Lituania", "LU": "Luxemburgo", "LV": "Letonia", "MA": "Marruecos",
    "MX": "México", "MY": "Malasia", "NG": "Nigeria", "NI": "Nicaragua", "NL": "Países Bajos", "NO": "Noruega", "NZ": "Nueva Zelanda", "PA": "Panamá", "PE": "Perú", "PH": "Filipinas", "PK": "Pakistán", "PL": "Polonia", "PR": "Puerto Rico",
    "PT": "Portugal", "PY": "Paraguay", "RO": "Rumanía", "RS": "Serbia", "RU": "Rusia", "SA": "Arabia Saudí", "SE": "Suecia", "SG": "Singapur", "SI": "Eslovenia", "SK": "Eslovaquia", "SV": "El Salvador", "TH": "Tailandia", "TN": "Túnez",
    "TR": "Turquía", "TW": "Taiwán", "UA": "Ucrania", "US": "Estados Unidos", "UY": "Uruguay", "VE": "Venezuela", "VN": "Vietnam", "ZA": "Sudáfrica",
}


def simple(text):
    """Without accents, capitals nor signs: as somebody would write it in a hurry."""
    text = "".join(c for c in unicodedata.normalize("NFD", text.replace("ł", "l")) if not unicodedata.combining(c)).casefold()
    return " ".join("".join(c if c.isalnum() else " " for c in text).split())


def table(name):
    with open(f"{HERE}/{name}", encoding="utf-8") as f:
        return [l.rstrip("\n").split("\t") for l in f if l.strip() and l[0] != "#"]


def all_():
    """Each one with its country, in the order of the system: the main one of each country comes first."""
    return {f[2]: f[0] for f in table("zone.tab")}


def known(zone):
    return zone == UTC or zone in all_()


def name(zone, lang):
    return (SPANISH.get(zone) if lang == "es" else None) or WRITTEN.get(zone) or zone.rsplit("/", 1)[-1].replace("_", " ")


def hour(zone, at=None):
    """The hour there, and how far it is from UTC now."""
    now = (at or datetime.datetime.now(datetime.timezone.utc)).astimezone(zoneinfo.ZoneInfo("Etc/UTC" if zone == UTC else zone))
    minutes = int(now.utcoffset().total_seconds() // 60)
    h, m = divmod(abs(minutes), 60)
    return now.strftime("%H:%M"), "UTC" + (f"{'-' if minutes < 0 else '+'}{h}" + (f":{m:02}" if m else "") if minutes else "")


def find(text, lang):
    """The ones that a text may mean, the likeliest first, as [zone, name]. The name says the other city that was asked for."""
    q, found = simple(text), []
    if not q:
        return []
    countries = {f[0]: f[1] for f in table("iso3166.tab")}
    begins = lambda what: simple(what).startswith(q)
    word = lambda what: f" {q}" in f" {simple(what)}"
    for n, (z, c) in enumerate([*all_().items(), (UTC, "")]):
        shown, same = name(z, lang), SAME_HOUR.get(z, [])
        own = [shown, name(z, "en"), name(z, "es"), z.rsplit("/", 1)[-1]]
        other = next((s for s in same if begins(s)), None) or next((s for s in same if word(s)), None)
        land = (countries.get(c, ""), COUNTRIES.get(c, ""))
        # "Spain" is the country before Port of Spain.
        if any(map(begins, own)) or q in map(simple, land):
            rank = 0
        elif other:
            rank, shown = 1, f"{shown} ({other})"
        elif any(map(word, own)):
            rank = 2
        elif any(map(word, land)) or simple(z) == q:
            rank = 3
        else:
            continue
        found.append((rank, n, z, shown))
    return [(z, shown) for _, _, z, shown in sorted(found)]


def likely(keyboard, lang):
    first = [ONLY[keyboard]] if keyboard in ONLY else LIKELY.get(keyboard, [])
    return [(z, name(z, lang)) for z in (*first, UTC)]


def for_the_page():
    """The same places for the page of the node, which is in English: `zones.py >crates/oxhive-vm/ui/zones.js`."""
    countries = {f[0]: f[1] for f in table("iso3166.tab")}
    rows = []
    for z, c in all_().items():
        cities = dict.fromkeys([name(z, "en"), name(z, "es"), z.rsplit("/", 1)[-1].replace("_", " "), *SAME_HOUR.get(z, [])])
        rows.append([z, list(cities), list(dict.fromkeys(filter(None, [countries.get(c), COUNTRIES.get(c)])))])
    return "// Written by packaging/iso/zones.py: each time zone, its cities (first the name that is shown) and its country.\nexport default [\n" + "".join(f"  {json.dumps(r, ensure_ascii=False)},\n" for r in rows) + "];\n"


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    print(for_the_page(), end="")
