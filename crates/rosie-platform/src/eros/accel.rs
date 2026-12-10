//! The accelerometer through IIO sysfs (mainline `st_accel`, SC7A20 on the PB970).
//!
//! `/sys/bus/iio/devices/iio:deviceN/name` is `sc7a20` (any name ending in `accel` is
//! accepted too). Every `in_accel_*_raw` read makes the chip do a one-shot conversion, so a
//! reading costs three small reads: poll slowly, never in a loop. The value is
//! `raw * scale` (m/s^2), `scale` from `in_accel_<axis>_scale` or else `in_accel_scale`;
//! a mount matrix (`in_accel_mount_matrix` or `mount_matrix`, "a, b, c; d, e, f; g, h, i")
//! is applied when present.
use crate::Accel;
use std::io;
use std::path::{Path, PathBuf};

pub struct ErosAccel {
    dir: PathBuf,
}

impl ErosAccel {
    /// Look for the sensor under `root` (`/sys/bus/iio/devices`).
    pub fn open(root: &Path) -> Option<ErosAccel> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(root)
            .ok()?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("iio:device"))
            .map(|e| e.path())
            .filter(|d| {
                std::fs::read_to_string(d.join("name"))
                    .map(|n| {
                        let n = n.trim();
                        n == "sc7a20" || n.ends_with("accel")
                    })
                    .unwrap_or(false)
            })
            .collect();
        found.sort();
        found.into_iter().next().map(|dir| ErosAccel { dir })
    }
}

fn num(path: &Path) -> io::Result<f32> {
    std::fs::read_to_string(path)?
        .trim()
        .parse::<f32>()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display())))
}

/// "a, b, c; d, e, f; g, h, i" as rows; `None` when it is not 3 x 3 numbers.
pub fn parse_matrix(s: &str) -> Option<[[f32; 3]; 3]> {
    let mut m = [[0f32; 3]; 3];
    let rows: Vec<&str> = s.trim().split(';').collect();
    if rows.len() != 3 {
        return None;
    }
    for (i, r) in rows.iter().enumerate() {
        let v: Vec<f32> = r.split(',').map(|t| t.trim().parse().ok()).collect::<Option<_>>()?;
        if v.len() != 3 {
            return None;
        }
        m[i].copy_from_slice(&v);
    }
    Some(m)
}

impl Accel for ErosAccel {
    fn read(&mut self) -> io::Result<[f32; 3]> {
        let common = num(&self.dir.join("in_accel_scale")).ok();
        let mut v = [0f32; 3];
        for (i, a) in ["x", "y", "z"].iter().enumerate() {
            let raw = num(&self.dir.join(format!("in_accel_{a}_raw")))?;
            let scale = num(&self.dir.join(format!("in_accel_{a}_scale"))).ok().or(common).unwrap_or(1.0);
            v[i] = raw * scale;
        }
        let matrix = ["in_accel_mount_matrix", "mount_matrix"]
            .iter()
            .find_map(|n| std::fs::read_to_string(self.dir.join(n)).ok())
            .and_then(|s| parse_matrix(&s));
        Ok(match matrix {
            Some(m) => [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2]),
            None => v,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake IIO root, unique per test (the thread name).
    fn fake(name: &str, files: &[(&str, &str)]) -> Root {
        let t = std::thread::current();
        let tag = t.name().unwrap_or("t").replace("::", "-");
        let root = Root(std::env::temp_dir().join(format!("rosie-accel-{}-{tag}", std::process::id())));
        let _ = std::fs::remove_dir_all(&root.0);
        let d = root.0.join("iio:device0");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("name"), format!("{name}\n")).unwrap();
        for (f, c) in files {
            std::fs::write(d.join(f), format!("{c}\n")).unwrap();
        }
        root
    }

    struct Root(PathBuf);
    impl Root {
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const RAW: [(&str, &str); 3] = [("in_accel_x_raw", "100"), ("in_accel_y_raw", "-200"), ("in_accel_z_raw", "50")];

    #[test]
    fn raw_times_common_scale() {
        let mut files = RAW.to_vec();
        files.push(("in_accel_scale", "0.5"));
        let root = fake("sc7a20", &files);
        let mut a = ErosAccel::open(root.path()).unwrap();
        assert_eq!(a.read().unwrap(), [50.0, -100.0, 25.0]);
    }

    #[test]
    fn per_axis_scale_wins() {
        let mut files = RAW.to_vec();
        files.extend([("in_accel_scale", "1"), ("in_accel_y_scale", "0.1")]);
        let root = fake("lis3dh_accel", &files);
        let mut a = ErosAccel::open(root.path()).unwrap();
        let v = a.read().unwrap();
        assert_eq!(v[0], 100.0);
        assert!((v[1] + 20.0).abs() < 1e-4);
    }

    #[test]
    fn mount_matrix_is_applied() {
        let mut files = RAW.to_vec();
        files.extend([("in_accel_scale", "1"), ("in_accel_mount_matrix", "0, 1, 0; -1, 0, 0; 0, 0, 1")]);
        let root = fake("sc7a20", &files);
        let mut a = ErosAccel::open(root.path()).unwrap();
        assert_eq!(a.read().unwrap(), [-200.0, -100.0, 50.0]);
    }

    #[test]
    fn other_devices_and_missing_files() {
        let root = fake("axp20x-battery", &RAW);
        assert!(ErosAccel::open(root.path()).is_none());
        assert!(ErosAccel::open(Path::new("/nonexistent/iio")).is_none());
        let root = fake("sc7a20", &[("in_accel_x_raw", "1")]);
        assert!(ErosAccel::open(root.path()).unwrap().read().is_err());
        assert_eq!(parse_matrix("1, 0; 0"), None);
    }
}
