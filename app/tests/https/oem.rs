pub fn oem(day: &str, peer: bool) -> String {
    let name = if peer { "PEER" } else { "PRIMARY" };
    let mut body = format!(
        "CCSDS_OEM_VERS = 2.0\nCREATION_DATE = {day}T00:00:00Z\nORIGINATOR = FIXTURE\nMETA_START\nOBJECT_NAME = {name}\nOBJECT_ID = 2031-001A\nCENTER_NAME = EARTH\nREF_FRAME = EME2000\nTIME_SYSTEM = UTC\nSTART_TIME = {day}T00:00:00Z\nSTOP_TIME = {day}T00:10:00Z\nMETA_STOP"
    );
    for i in 0..=10 {
        let t = f64::from(i * 60 - 300);
        let (x, vz) = if peer { (6900.25, 0.1) } else { (6900., 0.) };
        body.push_str(&format!(
            "\n{day}T00:{i:02}:00.000Z {x} {} {} 0 7.6 {vz}",
            7.6 * t,
            vz * t
        ));
    }
    body
}
