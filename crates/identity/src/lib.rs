//! Who is talking to Nyx: the owner, a guest or a stranger. Everything stays on this PC.
//!
//! A voice or face match only says who may speak a harmless command. Nothing here can approve
//! anything: the approval sheet and Kübra's code stay as they are.

pub mod code;
pub mod decide;
pub mod face;
pub mod session;
pub mod store;
#[cfg(windows)]
pub mod win;

/// How alike two embeddings are, -1 to 1; 0 when they cannot be compared.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    let dot = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(x, y)| x * y).sum::<f32>();
    let norm = (dot(a, a) * dot(b, b)).sqrt();
    if norm > 0.0 { dot(a, b) / norm } else { 0.0 }
}

/// The mean of the unit vectors of several takes, what an enrollment keeps.
pub fn average(takes: &[Vec<f32>]) -> Option<Vec<f32>> {
    let mut sum = vec![0.0; takes.first()?.len()];
    for take in takes {
        let norm = take.iter().map(|x| x * x).sum::<f32>().sqrt();
        if take.len() != sum.len() || norm <= 0.0 {
            return None;
        }
        for (sum, x) in sum.iter_mut().zip(take) {
            *sum += x / norm / takes.len() as f32;
        }
    }
    Some(sum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn likeness() {
        assert!((cosine(&[1.0, 2.0], &[2.0, 4.0]) - 1.0).abs() < 1e-6);
        assert_eq!(cosine(&[1.0, 0.0], &[0.0, 1.0]), 0.0);
        assert_eq!(cosine(&[1.0], &[1.0, 0.0]), 0.0);
        assert_eq!(cosine(&[0.0], &[0.0]), 0.0);
        assert_eq!(
            average(&[vec![2.0, 0.0], vec![0.0, 3.0]]),
            Some(vec![0.5, 0.5])
        );
        assert_eq!(average(&[]), None);
        assert_eq!(average(&[vec![1.0], vec![1.0, 2.0]]), None);
    }
}
