//! SVG path data (`d`) to PDF path segments: every command, absolute and
//! relative (M L H V C S Q T A Z), with quadratics raised to cubics and
//! elliptical arcs split into cubics of at most a quarter turn. Malformed
//! data ends the path where it stops making sense, as browsers do.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    Move(f64, f64),
    Line(f64, f64),
    Cubic(f64, f64, f64, f64, f64, f64),
    Close,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn skip(&mut self) {
        while let Some(&b) = self.bytes.get(self.at) {
            if b.is_ascii_whitespace() || b == b',' {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn number(&mut self) -> Option<f64> {
        self.skip();
        let start = self.at;
        let b = self.bytes;
        if matches!(b.get(self.at), Some(b'+' | b'-')) {
            self.at += 1;
        }
        let mut digits = false;
        while b.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
            digits = true;
        }
        if b.get(self.at) == Some(&b'.') {
            self.at += 1;
            while b.get(self.at).is_some_and(u8::is_ascii_digit) {
                self.at += 1;
                digits = true;
            }
        }
        if !digits {
            self.at = start;
            return None;
        }
        if matches!(b.get(self.at), Some(b'e' | b'E')) {
            let mark = self.at;
            self.at += 1;
            if matches!(b.get(self.at), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if b.get(self.at).is_some_and(u8::is_ascii_digit) {
                while b.get(self.at).is_some_and(u8::is_ascii_digit) {
                    self.at += 1;
                }
            } else {
                self.at = mark;
            }
        }
        std::str::from_utf8(&b[start..self.at]).ok()?.parse().ok()
    }

    /// An arc flag: a lone 0 or 1, which may run into the next number.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let f = match self.bytes.get(self.at)? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.at += 1;
        Some(f)
    }
}

pub fn parse(d: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut r = Reader {
        bytes: d.as_bytes(),
        at: 0,
    };
    let (mut x, mut y) = (0.0f64, 0.0f64);
    let (mut sx, mut sy) = (0.0, 0.0);
    // The last control point, for S and T.
    let mut last_cubic: Option<(f64, f64)> = None;
    let mut last_quad: Option<(f64, f64)> = None;
    let mut command = 0u8;
    loop {
        r.skip();
        let Some(&b) = r.bytes.get(r.at) else { break };
        if b.is_ascii_alphabetic() {
            command = b;
            r.at += 1;
        } else if command == 0 {
            break;
        }
        let relative = command.is_ascii_lowercase();
        let (ox, oy) = if relative { (x, y) } else { (0.0, 0.0) };
        let mut cubic = None;
        let mut quad = None;
        match command.to_ascii_uppercase() {
            b'Z' => {
                out.push(Segment::Close);
                x = sx;
                y = sy;
                command = 0;
            }
            b'M' => {
                let (Some(nx), Some(ny)) = (r.number(), r.number()) else {
                    break;
                };
                x = ox + nx;
                y = oy + ny;
                sx = x;
                sy = y;
                out.push(Segment::Move(x, y));
                // Further pairs are lines.
                command = if relative { b'l' } else { b'L' };
            }
            b'L' => {
                let (Some(nx), Some(ny)) = (r.number(), r.number()) else {
                    break;
                };
                x = ox + nx;
                y = oy + ny;
                out.push(Segment::Line(x, y));
            }
            b'H' => {
                let Some(nx) = r.number() else { break };
                x = ox + nx;
                out.push(Segment::Line(x, y));
            }
            b'V' => {
                let Some(ny) = r.number() else { break };
                y = oy + ny;
                out.push(Segment::Line(x, y));
            }
            b'C' | b'S' => {
                let (x1, y1) = if command.eq_ignore_ascii_case(&b'C') {
                    let (Some(a), Some(b)) = (r.number(), r.number()) else {
                        break;
                    };
                    (ox + a, oy + b)
                } else {
                    match last_cubic {
                        Some((cx, cy)) => (2.0 * x - cx, 2.0 * y - cy),
                        None => (x, y),
                    }
                };
                let (Some(a), Some(b), Some(c), Some(e)) =
                    (r.number(), r.number(), r.number(), r.number())
                else {
                    break;
                };
                let (x2, y2, nx, ny) = (ox + a, oy + b, ox + c, oy + e);
                out.push(Segment::Cubic(x1, y1, x2, y2, nx, ny));
                cubic = Some((x2, y2));
                x = nx;
                y = ny;
            }
            b'Q' | b'T' => {
                let (qx, qy) = if command.eq_ignore_ascii_case(&b'Q') {
                    let (Some(a), Some(b)) = (r.number(), r.number()) else {
                        break;
                    };
                    (ox + a, oy + b)
                } else {
                    match last_quad {
                        Some((cx, cy)) => (2.0 * x - cx, 2.0 * y - cy),
                        None => (x, y),
                    }
                };
                let (Some(a), Some(b)) = (r.number(), r.number()) else {
                    break;
                };
                let (nx, ny) = (ox + a, oy + b);
                out.push(Segment::Cubic(
                    x + 2.0 / 3.0 * (qx - x),
                    y + 2.0 / 3.0 * (qy - y),
                    nx + 2.0 / 3.0 * (qx - nx),
                    ny + 2.0 / 3.0 * (qy - ny),
                    nx,
                    ny,
                ));
                quad = Some((qx, qy));
                x = nx;
                y = ny;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(angle)) = (r.number(), r.number(), r.number()) else {
                    break;
                };
                let (Some(large), Some(sweep)) = (r.flag(), r.flag()) else {
                    break;
                };
                let (Some(a), Some(b)) = (r.number(), r.number()) else {
                    break;
                };
                let (nx, ny) = (ox + a, oy + b);
                arc(&mut out, (x, y), (nx, ny), rx, ry, angle, large, sweep);
                x = nx;
                y = ny;
            }
            _ => break,
        }
        last_cubic = cubic;
        last_quad = quad;
    }
    out
}

/// An elliptical arc (SVG implementation notes, F.6) as cubics.
#[allow(clippy::too_many_arguments)]
fn arc(
    out: &mut Vec<Segment>,
    from: (f64, f64),
    to: (f64, f64),
    rx: f64,
    ry: f64,
    angle: f64,
    large: bool,
    sweep: bool,
) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 || from == to {
        if from != to {
            out.push(Segment::Line(to.0, to.1));
        }
        return;
    }
    let phi = angle.to_radians();
    let (cos, sin) = (phi.cos(), phi.sin());
    let dx = (from.0 - to.0) / 2.0;
    let dy = (from.1 - to.1) / 2.0;
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coef = if den == 0.0 {
        0.0
    } else {
        (num / den).max(0.0).sqrt()
    };
    if large == sweep {
        coef = -coef;
    }
    let cx1 = coef * rx * y1 / ry;
    let cy1 = -coef * ry * x1 / rx;
    let cx = cos * cx1 - sin * cy1 + (from.0 + to.0) / 2.0;
    let cy = sin * cx1 + cos * cy1 + (from.1 + to.1) / 2.0;
    let vector_angle =
        |ux: f64, uy: f64, vx: f64, vy: f64| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let theta1 = vector_angle(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut delta = vector_angle(
        (x1 - cx1) / rx,
        (y1 - cy1) / ry,
        (-x1 - cx1) / rx,
        (-y1 - cy1) / ry,
    );
    if !sweep && delta > 0.0 {
        delta -= std::f64::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f64::consts::TAU;
    }
    let parts = (delta.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = delta / parts as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |t: f64| {
        let (ct, st) = (t.cos(), t.sin());
        (
            cx + rx * ct * cos - ry * st * sin,
            cy + rx * ct * sin + ry * st * cos,
        )
    };
    let derivative = |t: f64| {
        let (ct, st) = (t.cos(), t.sin());
        (
            -rx * st * cos - ry * ct * sin,
            -rx * st * sin + ry * ct * cos,
        )
    };
    let mut t = theta1;
    for i in 0..parts {
        let t2 = t + step;
        let p1 = point(t);
        let d1 = derivative(t);
        let p2 = if i + 1 == parts { to } else { point(t2) };
        let d2 = derivative(t2);
        out.push(Segment::Cubic(
            p1.0 + k * d1.0,
            p1.1 + k * d1.1,
            p2.0 - k * d2.0,
            p2.1 - k * d2.1,
            p2.0,
            p2.1,
        ));
        t = t2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_absolute_and_relative() {
        let s = parse("M10 20L30 40l5-5H0v10Z");
        assert_eq!(
            s,
            vec![
                Segment::Move(10.0, 20.0),
                Segment::Line(30.0, 40.0),
                Segment::Line(35.0, 35.0),
                Segment::Line(0.0, 35.0),
                Segment::Line(0.0, 45.0),
                Segment::Close
            ]
        );
        // Implicit lines after a move, numbers running together.
        assert_eq!(parse("m1.5.5 2-1").len(), 2);
        assert_eq!(parse("M0 0 1e1 0")[1], Segment::Line(10.0, 0.0));
    }

    #[test]
    fn arcs_end_where_asked() {
        let s = parse("M0 0A10 10 0 0 1 20 0");
        let Some(Segment::Cubic(.., x, y)) = s.last() else {
            panic!("{s:?}")
        };
        assert!((x - 20.0).abs() < 1e-9 && y.abs() < 1e-9);
        assert_eq!(s.len(), 3);
    }
}
