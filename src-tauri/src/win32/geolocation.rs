//! « Use my current location » for the weather tile: the Windows Location API (Wi-Fi / IP positioning, the same
//! source the Windows Weather app uses). It needs Settings > Privacy & security > Location on, with « Let desktop apps
//! access your location » on; otherwise the weather stays on the city chosen in Settings.

use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator, PositionAccuracy};

/// Latitude, longitude, or why there is none ("location-off" when Windows denies it).
pub fn locate() -> Result<(f64, f64), String> {
    let access = Geolocator::RequestAccessAsync().and_then(|op| op.join()).map_err(|e| e.message().to_string())?;
    if access != GeolocationAccessStatus::Allowed {
        return Err("location-off".into());
    }
    let locator = Geolocator::new().map_err(|e| e.message().to_string())?;
    // City-level is enough for a forecast and avoids switching GPS hardware on.
    let _ = locator.SetDesiredAccuracy(PositionAccuracy::Default);
    let p = locator
        .GetGeopositionAsync()
        .and_then(|op| op.join())
        .and_then(|g| g.Coordinate())
        .and_then(|c| c.Point())
        .and_then(|pt| pt.Position())
        .map_err(|e| e.message().to_string())?;
    Ok((p.Latitude, p.Longitude))
}
