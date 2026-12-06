//! World airports for the METAR temperature template (the create page's
//! picker lists the same ones, web/src/lib/airports.ts). Each code was
//! checked against the Aviation Weather Center's METAR API
//! (aviationweather.gov/api/data/metar) when the list was written: it
//! returned a report with a numeric temperature.

/// (ICAO code, display name, city, country).
pub const AIRPORTS: &[(&str, &str, &str, &str)] = &[
    ("EGLL", "London Heathrow", "London", "United Kingdom"),
    ("EGKK", "London Gatwick", "London", "United Kingdom"),
    ("LFPG", "Paris Charles de Gaulle", "Paris", "France"),
    ("EDDF", "Frankfurt", "Frankfurt", "Germany"),
    ("EDDM", "Munich", "Munich", "Germany"),
    ("EDDB", "Berlin Brandenburg", "Berlin", "Germany"),
    ("LEMD", "Madrid Barajas", "Madrid", "Spain"),
    ("LEBL", "Barcelona El Prat", "Barcelona", "Spain"),
    ("LIRF", "Rome Fiumicino", "Rome", "Italy"),
    ("LIMC", "Milan Malpensa", "Milan", "Italy"),
    ("EHAM", "Amsterdam Schiphol", "Amsterdam", "Netherlands"),
    ("EBBR", "Brussels", "Brussels", "Belgium"),
    ("LSZH", "Zurich", "Zurich", "Switzerland"),
    ("LOWW", "Vienna", "Vienna", "Austria"),
    ("EKCH", "Copenhagen Kastrup", "Copenhagen", "Denmark"),
    ("ESSA", "Stockholm Arlanda", "Stockholm", "Sweden"),
    ("ENGM", "Oslo Gardermoen", "Oslo", "Norway"),
    ("EFHK", "Helsinki-Vantaa", "Helsinki", "Finland"),
    ("EIDW", "Dublin", "Dublin", "Ireland"),
    ("LPPT", "Lisbon", "Lisbon", "Portugal"),
    ("LGAV", "Athens", "Athens", "Greece"),
    ("EPWA", "Warsaw Chopin", "Warsaw", "Poland"),
    ("LKPR", "Prague", "Prague", "Czechia"),
    ("LHBP", "Budapest", "Budapest", "Hungary"),
    ("LROP", "Bucharest Otopeni", "Bucharest", "Romania"),
    ("LTFM", "Istanbul", "Istanbul", "Turkey"),
    ("OMDB", "Dubai", "Dubai", "United Arab Emirates"),
    ("OTHH", "Doha Hamad", "Doha", "Qatar"),
    ("OERK", "Riyadh King Khalid", "Riyadh", "Saudi Arabia"),
    ("LLBG", "Tel Aviv Ben Gurion", "Tel Aviv", "Israel"),
    ("HECA", "Cairo", "Cairo", "Egypt"),
    ("GMMN", "Casablanca Mohammed V", "Casablanca", "Morocco"),
    ("DNMM", "Lagos Murtala Muhammed", "Lagos", "Nigeria"),
    ("DGAA", "Accra Kotoka", "Accra", "Ghana"),
    ("HAAB", "Addis Ababa Bole", "Addis Ababa", "Ethiopia"),
    ("HKJK", "Nairobi Jomo Kenyatta", "Nairobi", "Kenya"),
    ("FAOR", "Johannesburg O. R. Tambo", "Johannesburg", "South Africa"),
    ("FACT", "Cape Town", "Cape Town", "South Africa"),
    ("VABB", "Mumbai", "Mumbai", "India"),
    ("VIDP", "Delhi Indira Gandhi", "Delhi", "India"),
    ("VOBL", "Bengaluru Kempegowda", "Bengaluru", "India"),
    ("OPKC", "Karachi Jinnah", "Karachi", "Pakistan"),
    ("VGHS", "Dhaka Shahjalal", "Dhaka", "Bangladesh"),
    ("WSSS", "Singapore Changi", "Singapore", "Singapore"),
    ("WMKK", "Kuala Lumpur", "Kuala Lumpur", "Malaysia"),
    ("WIII", "Jakarta Soekarno-Hatta", "Jakarta", "Indonesia"),
    ("VTBS", "Bangkok Suvarnabhumi", "Bangkok", "Thailand"),
    ("VVTS", "Ho Chi Minh City Tan Son Nhat", "Ho Chi Minh City", "Vietnam"),
    ("RPLL", "Manila Ninoy Aquino", "Manila", "Philippines"),
    ("VHHH", "Hong Kong", "Hong Kong", "Hong Kong"),
    ("RCTP", "Taipei Taoyuan", "Taipei", "Taiwan"),
    ("ZGGG", "Guangzhou Baiyun", "Guangzhou", "China"),
    ("ZSPD", "Shanghai Pudong", "Shanghai", "China"),
    ("ZBAA", "Beijing Capital", "Beijing", "China"),
    ("RKSI", "Seoul Incheon", "Seoul", "South Korea"),
    ("RJTT", "Tokyo Haneda", "Tokyo", "Japan"),
    ("RJAA", "Tokyo Narita", "Tokyo", "Japan"),
    ("RJBB", "Osaka Kansai", "Osaka", "Japan"),
    ("YSSY", "Sydney", "Sydney", "Australia"),
    ("YMML", "Melbourne", "Melbourne", "Australia"),
    ("YBBN", "Brisbane", "Brisbane", "Australia"),
    ("YPPH", "Perth", "Perth", "Australia"),
    ("NZAA", "Auckland", "Auckland", "New Zealand"),
    ("SBGR", "São Paulo Guarulhos", "São Paulo", "Brazil"),
    ("SBGL", "Rio de Janeiro Galeão", "Rio de Janeiro", "Brazil"),
    ("SAEZ", "Buenos Aires Ezeiza", "Buenos Aires", "Argentina"),
    ("SCEL", "Santiago", "Santiago", "Chile"),
    ("SPJC", "Lima Jorge Chávez", "Lima", "Peru"),
    ("SKBO", "Bogotá El Dorado", "Bogotá", "Colombia"),
    ("MPTO", "Panama City Tocumen", "Panama City", "Panama"),
    ("MMMX", "Mexico City", "Mexico City", "Mexico"),
    ("MMUN", "Cancún", "Cancún", "Mexico"),
    ("CYYZ", "Toronto Pearson", "Toronto", "Canada"),
    ("CYUL", "Montreal Trudeau", "Montreal", "Canada"),
    ("CYVR", "Vancouver", "Vancouver", "Canada"),
    ("KJFK", "New York JFK", "New York", "United States"),
    ("KORD", "Chicago O'Hare", "Chicago", "United States"),
    ("KLAX", "Los Angeles", "Los Angeles", "United States"),
];

/// An airport's display name ("London Heathrow"), when the list has its code.
pub fn name(icao: &str) -> Option<&'static str> {
    AIRPORTS.iter().find(|a| a.0 == icao).map(|a| a.1)
}

/// The airport's (name, city, country), when the list has its code.
pub fn by_code(icao: &str) -> Option<(&'static str, &'static str, &'static str)> {
    AIRPORTS.iter().find(|a| a.0 == icao).map(|a| (a.1, a.2, a.3))
}

/// A four-character ICAO location indicator as the METAR template writes it: A–Z and 0–9, upper case.
pub fn icao_ok(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_and_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for a in AIRPORTS {
            assert!(icao_ok(a.0), "{}", a.0);
            assert!(seen.insert(a.0), "{} twice", a.0);
            assert!(!a.1.is_empty() && !a.2.is_empty() && !a.3.is_empty());
        }
        assert!(AIRPORTS.len() >= 60);
        assert_eq!(name("EGLL"), Some("London Heathrow"));
        assert_eq!(name("egll"), None);
        assert!(!icao_ok("EGL") && !icao_ok("egll") && !icao_ok("EGLL1") && !icao_ok("EG-L"));
    }
}
