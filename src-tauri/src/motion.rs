/// A damped spring, stepped in seconds; return position and velocity.
pub fn spring(position: f64, velocity: f64, target: f64, dt: f64) -> (f64, f64) {
    let dt = dt.clamp(0.001, 0.032);
    if (target - position).abs() < 0.7 && velocity.abs() < 3.0 {
        return (target, 0.0);
    }
    let velocity = velocity + ((target - position) * 140.0 - velocity * 24.0) * dt;
    (position + velocity * dt, velocity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_without_overshoot_at_varied_frame_rates() {
        for dt in [0.008, 0.016, 0.032] {
            let (mut p, mut v) = (-300.0, 0.0);
            for _ in 0..1000 {
                (p, v) = spring(p, v, 100.0, dt);
                assert!((-300.0..=100.0001).contains(&p));
            }
            assert!((p - 100.0).abs() < 0.01);
        }
    }
}
