//! Decode a VIN: manufacturer (from the first 3 characters, the WMI), model year,
//! country and whether the check digit is right.
//!
//! The WMI table covers the most common makes sold in North America, Europe, Japan
//! and Korea (source: Wikipedia's Vehicle identification number article). Unknown
//! codes still decode the year and check digit; the make just shows as unknown.

use serde_json::{json, Value};

/// WMI -> (make slug, maker note, country)
pub static WMI: &[(&str, &str, &str, &str)] = &[
    // Honda / Acura
    ("JHM", "honda", "Honda car", "Japan"),
    ("JHL", "honda", "Honda MPV/SUV", "Japan"),
    ("1HG", "honda", "Honda of America Mfg. (Ohio)", "United States"),
    ("19X", "honda", "Honda Manufacturing of Indiana", "United States"),
    ("2HG", "honda", "Honda of Canada Manufacturing", "Canada"),
    ("5FN", "honda", "Honda Manufacturing of Alabama", "United States"),
    ("SHH", "honda", "Honda UK Manufacturing", "United Kingdom"),
    ("JH4", "acura", "Acura car", "Japan"),
    ("19U", "acura", "Honda of America Mfg. (Ohio)", "United States"),
    ("19V", "acura", "Honda Manufacturing of Indiana", "United States"),
    ("2HH", "acura", "Honda of Canada Manufacturing", "Canada"),
    ("5J8", "acura", "Honda of America Mfg. (Ohio)", "United States"),
    ("5FR", "acura", "Honda Manufacturing of Alabama", "United States"),
    // Toyota / Lexus
    ("JTD", "toyota", "Toyota car", "Japan"),
    ("JT3", "toyota", "Toyota MPV/SUV", "Japan"),
    ("4T1", "toyota", "Toyota Motor Manufacturing Kentucky", "United States"),
    ("2T1", "toyota", "Toyota car", "Canada"),
    ("5YF", "toyota", "Toyota car (TMMMS)", "United States"),
    ("JT6", "lexus", "Lexus SUV", "Japan"),
    ("JTJ", "lexus", "Lexus SUV", "Japan"),
    ("JT8", "lexus", "Lexus car", "Japan"),
    ("JTH", "lexus", "Lexus car", "Japan"),
    ("2T2", "lexus", "Lexus SUV", "Canada"),
    ("58A", "lexus", "Lexus car (TMMK)", "United States"),
    // Nissan / Infiniti
    ("JN1", "nissan", "Nissan or Infiniti car", "Japan"),
    ("JN8", "nissan", "Nissan or Infiniti SUV", "Japan"),
    ("1N4", "nissan", "Nissan car", "United States"),
    ("1N6", "nissan", "Nissan truck", "United States"),
    ("3N1", "nissan", "Nissan car", "Mexico"),
    ("SJN", "nissan", "Nissan Motor Manufacturing UK", "United Kingdom"),
    ("JNK", "infiniti", "Infiniti car", "Japan"),
    ("JNR", "infiniti", "Infiniti SUV", "Japan"),
    ("SJK", "infiniti", "Nissan Motor Manufacturing UK", "United Kingdom"),
    // Mazda / Subaru / Mitsubishi
    ("JM1", "mazda", "Mazda car", "Japan"),
    ("JM3", "mazda", "Mazda MPV/SUV", "Japan"),
    ("JMZ", "mazda", "Mazda (Europe export)", "Japan"),
    ("1YV", "mazda", "Mazda", "United States"),
    ("3MZ", "mazda", "Mazda car", "Mexico"),
    ("JF1", "subaru", "Subaru car", "Japan"),
    ("JF2", "subaru", "Subaru SUV", "Japan"),
    ("4S3", "subaru", "Subaru car", "United States"),
    ("4S4", "subaru", "Subaru SUV/MPV", "United States"),
    ("JA3", "mitsubishi", "Mitsubishi car", "Japan"),
    ("JA4", "mitsubishi", "Mitsubishi MPV/SUV", "Japan"),
    ("4A3", "mitsubishi", "Mitsubishi Motors car", "United States"),
    ("4A4", "mitsubishi", "Mitsubishi Motors SUV", "United States"),
    // Hyundai / Kia / Genesis
    ("KMH", "hyundai", "Hyundai car", "South Korea"),
    ("KM8", "hyundai", "Hyundai SUV", "South Korea"),
    ("5NP", "hyundai", "Hyundai car", "United States"),
    ("5NM", "hyundai", "Hyundai SUV", "United States"),
    ("2HM", "hyundai", "Hyundai", "Canada"),
    ("KNA", "kia", "Kia car", "South Korea"),
    ("KNC", "kia", "Kia car", "South Korea"),
    ("KNE", "kia", "Kia car", "South Korea"),
    ("KND", "kia", "Kia SUV/MPV", "South Korea"),
    ("5XX", "kia", "Kia car", "United States"),
    ("5XY", "kia", "Kia or Hyundai SUV", "United States"),
    ("3KP", "kia", "Kia or Hyundai car", "Mexico"),
    ("KMT", "genesis", "Genesis car", "South Korea"),
    ("KMU", "genesis", "Genesis SUV", "South Korea"),
    // Ford / Lincoln
    ("1FA", "ford", "Ford car", "United States"),
    ("1FM", "ford", "Ford MPV/SUV", "United States"),
    ("1FT", "ford", "Ford truck", "United States"),
    ("2FA", "ford", "Ford car", "Canada"),
    ("3FA", "ford", "Ford car", "Mexico"),
    ("WF0", "ford", "Ford of Europe", "Germany"),
    ("1LN", "lincoln", "Lincoln car", "United States"),
    ("2LN", "lincoln", "Lincoln car", "Canada"),
    ("3LN", "lincoln", "Lincoln car", "Mexico"),
    ("5LM", "lincoln", "Lincoln SUV", "United States"),
    // GM
    ("1G1", "chevrolet", "Chevrolet car", "United States"),
    ("1GC", "chevrolet", "Chevrolet truck", "United States"),
    ("1GN", "chevrolet", "Chevrolet MPV/SUV", "United States"),
    ("2G1", "chevrolet", "Chevrolet", "Canada"),
    ("3G1", "chevrolet", "Chevrolet car", "Mexico"),
    ("1GT", "gmc", "GMC truck", "United States"),
    ("1GK", "gmc", "GMC MPV/SUV", "United States"),
    ("2GT", "gmc", "GMC truck", "Canada"),
    ("3GT", "gmc", "GMC truck", "Mexico"),
    ("3GK", "gmc", "GMC SUV", "Mexico"),
    ("1G6", "cadillac", "Cadillac car", "United States"),
    ("1GY", "cadillac", "Cadillac SUV", "United States"),
    ("2G6", "cadillac", "Cadillac", "Canada"),
    ("3GY", "cadillac", "Cadillac SUV", "Mexico"),
    ("1G4", "buick", "Buick car", "United States"),
    ("5GA", "buick", "Buick MPV/SUV", "United States"),
    ("2G4", "buick", "Buick", "Canada"),
    ("3G4", "buick", "Buick car", "Mexico"),
    // Chrysler group (from 2012 these codes are shared by Chrysler, Dodge, Jeep and Ram)
    ("1C3", "chrysler", "Chrysler group car (any brand from 2012)", "United States"),
    ("2C3", "chrysler", "Chrysler group car (any brand from 2012)", "Canada"),
    ("3C3", "chrysler", "Chrysler group car (any brand from 2012)", "Mexico"),
    ("1C6", "ram", "Chrysler group truck (2012-)", "United States"),
    ("3C6", "ram", "Chrysler group truck (2012-)", "Mexico"),
    ("1B3", "dodge", "Dodge car (1981-2011)", "United States"),
    ("2B3", "dodge", "Dodge car (1981-2011)", "Canada"),
    ("3B3", "dodge", "Dodge car (1981-2011)", "Mexico"),
    ("1J4", "jeep", "Jeep SUV (1989-2011)", "United States"),
    ("1J8", "jeep", "Jeep SUV (2002-2011)", "United States"),
    // Tesla
    ("5YJ", "tesla", "Tesla", "United States"),
    ("7SA", "tesla", "Tesla SUV (2022-)", "United States"),
    ("7G2", "tesla", "Tesla Cybertruck / Semi", "United States"),
    ("LRW", "tesla", "Tesla", "China"),
    ("XP7", "tesla", "Tesla Europe", "Netherlands"),
    // Volkswagen group
    ("WVW", "volkswagen", "Volkswagen car", "Germany"),
    ("WVG", "volkswagen", "Volkswagen SUV", "Germany"),
    ("1VW", "volkswagen", "Volkswagen car", "United States"),
    ("1V2", "volkswagen", "Volkswagen SUV", "United States"),
    ("3VW", "volkswagen", "Volkswagen car", "Mexico"),
    ("3VV", "volkswagen", "Volkswagen SUV", "Mexico"),
    ("WAU", "audi", "Audi car", "Germany"),
    ("WUA", "audi", "Audi Sport / SUV", "Germany"),
    ("TRU", "audi", "Audi", "Hungary"),
    ("WP0", "porsche", "Porsche car", "Germany"),
    ("WP1", "porsche", "Porsche SUV", "Germany"),
    // BMW / Mini
    ("WBA", "bmw", "BMW car", "Germany"),
    ("WBS", "bmw", "BMW M car", "Germany"),
    ("WBX", "bmw", "BMW SUV", "Germany"),
    ("WBY", "bmw", "BMW i car", "Germany"),
    ("4US", "bmw", "BMW car", "United States"),
    ("5UX", "bmw", "BMW SUV", "United States"),
    ("3MW", "bmw", "BMW", "Mexico"),
    ("WMW", "mini", "Mini car", "United Kingdom / Netherlands"),
    ("WMZ", "mini", "Mini SUV", "Germany"),
    // Mercedes-Benz
    ("WDB", "mercedes-benz", "Mercedes-Benz", "Germany"),
    ("WDC", "mercedes-benz", "Mercedes-Benz SUV", "Germany"),
    ("WDD", "mercedes-benz", "Mercedes-Benz car", "Germany"),
    ("WDF", "mercedes-benz", "Mercedes-Benz van", "Germany"),
    ("4JG", "mercedes-benz", "Mercedes-Benz SUV", "United States"),
    ("55S", "mercedes-benz", "Mercedes-Benz car", "United States"),
    // Volvo / JLR / Fiat / Alfa
    ("YV1", "volvo", "Volvo car", "Sweden"),
    ("YV4", "volvo", "Volvo SUV", "Sweden"),
    ("7JR", "volvo", "Volvo car", "United States"),
    ("SAJ", "jaguar", "Jaguar", "United Kingdom"),
    ("SAD", "jaguar", "Jaguar SUV", "United Kingdom"),
    ("SAL", "land-rover", "Land Rover", "United Kingdom"),
    ("ZFA", "fiat", "Fiat car", "Italy"),
    ("ZFB", "fiat", "Fiat MPV/SUV", "Italy"),
    ("3E4", "fiat", "Fiat SUV", "Mexico"),
    ("ZAR", "alfa-romeo", "Alfa Romeo car", "Italy"),
];

pub static MAKES: &[(&str, &str)] = &[
    ("honda", "Honda"),
    ("acura", "Acura"),
    ("toyota", "Toyota"),
    ("lexus", "Lexus"),
    ("nissan", "Nissan"),
    ("infiniti", "Infiniti"),
    ("mazda", "Mazda"),
    ("subaru", "Subaru"),
    ("mitsubishi", "Mitsubishi"),
    ("hyundai", "Hyundai"),
    ("kia", "Kia"),
    ("genesis", "Genesis"),
    ("ford", "Ford"),
    ("lincoln", "Lincoln"),
    ("chevrolet", "Chevrolet"),
    ("gmc", "GMC"),
    ("cadillac", "Cadillac"),
    ("buick", "Buick"),
    ("chrysler", "Chrysler"),
    ("dodge", "Dodge"),
    ("jeep", "Jeep"),
    ("ram", "Ram"),
    ("tesla", "Tesla"),
    ("volkswagen", "Volkswagen"),
    ("audi", "Audi"),
    ("porsche", "Porsche"),
    ("bmw", "BMW"),
    ("mini", "Mini"),
    ("mercedes-benz", "Mercedes-Benz"),
    ("volvo", "Volvo"),
    ("jaguar", "Jaguar"),
    ("land-rover", "Land Rover"),
    ("fiat", "Fiat"),
    ("alfa-romeo", "Alfa Romeo"),
];

pub fn make_name(slug: &str) -> Option<&'static str> {
    MAKES.iter().find(|(s, _)| *s == slug).map(|(_, n)| *n)
}

fn translit(c: char) -> Option<u32> {
    match c {
        '0'..='9' => c.to_digit(10),
        'A'..='H' => Some(c as u32 - 'A' as u32 + 1),
        'J'..='N' => Some(c as u32 - 'J' as u32 + 1),
        'P' => Some(7),
        'R' => Some(9),
        'S'..='Z' => Some(c as u32 - 'S' as u32 + 2),
        _ => None,
    }
}

const WEIGHTS: [u32; 17] = [8, 7, 6, 5, 4, 3, 2, 10, 0, 9, 8, 7, 6, 5, 4, 3, 2];
/// 1980..2009, then repeats for 2010..2039
const YEAR_CODES: &str = "ABCDEFGHJKLMNPRSTVWXY123456789";

pub fn is_vin(vin: &str) -> bool {
    vin.len() == 17 && vin.chars().all(|c| c.is_ascii_digit() || (c.is_ascii_uppercase() && !"IOQ".contains(c)))
}

pub fn check_digit(vin: &str) -> char {
    let total: u32 = vin.chars().zip(WEIGHTS).map(|(c, w)| translit(c).unwrap_or(0) * w).sum();
    match total % 11 {
        10 => 'X',
        r => char::from_digit(r, 10).unwrap(),
    }
}

pub fn model_year(vin: &str) -> Option<i32> {
    let code = vin.chars().nth(9)?;
    let idx = YEAR_CODES.find(code)? as i32;
    let base = 1980 + idx;
    // cars/light trucks: a letter in position 7 means the 2010-2039 cycle
    Some(if vin.chars().nth(6)?.is_ascii_alphabetic() { base + 30 } else { base })
}

pub fn decode(vin: Option<&str>) -> Option<Value> {
    let vin = vin?.trim().to_uppercase();
    if vin.is_empty() {
        return None;
    }
    if !is_vin(&vin) {
        return Some(json!({"vin": vin, "valid": false, "make": null, "slug": null, "year": null,
                           "note": "Not a standard 17-character VIN."}));
    }
    let wmi = &vin[..3];
    let entry = WMI.iter().find(|(w, ..)| *w == wmi);
    let slug = entry.map(|e| e.1);
    let make = slug.and_then(make_name);
    let year = model_year(&vin);
    let label: Vec<String> = [year.map(|y| y.to_string()), make.map(str::to_string)].into_iter().flatten().collect();
    Some(json!({
        "vin": vin,
        "valid": true,
        "check_digit_ok": check_digit(&vin) == vin.chars().nth(8).unwrap(),
        "wmi": wmi,
        "slug": slug,
        "make": make,
        "maker": entry.map(|e| e.2),
        "country": entry.map(|e| e.3),
        "year": year,
        "plant_code": &vin[10..11],
        "serial": &vin[11..],
        "label": if label.is_empty() { Value::Null } else { Value::String(label.join(" ")) },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vin_decoding() {
        let v = decode(Some("1M8GDM9AXKP042788")).unwrap(); // the textbook VIN: valid check digit, 1989
        assert_eq!(v["check_digit_ok"], true);
        assert_eq!(v["year"], 1989);
        assert!(v["make"].is_null());
        let si = decode(Some("2hgfe1e54ph000001")).unwrap();
        assert_eq!((si["make"].as_str(), si["year"].as_i64(), si["country"].as_str()), (Some("Honda"), Some(2023), Some("Canada")));
        assert_eq!(si["check_digit_ok"], true);
        assert_eq!(si["label"], "2023 Honda");
        assert_eq!(decode(Some("2HGFE1E50PH000001")).unwrap()["check_digit_ok"], false);
        assert_eq!(decode(Some("1HGCM82633A12345")).unwrap()["valid"], false); // 16 characters
        assert_eq!(decode(Some("IHGCM82633A123456")).unwrap()["valid"], false); // letter I never appears
        assert!(WMI.iter().all(|(_, slug, ..)| make_name(slug).is_some()));
    }
}
