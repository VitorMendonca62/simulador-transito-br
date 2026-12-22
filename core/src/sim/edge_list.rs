//! Lista ordenada dos veículos de uma aresta. A grande maioria das arestas tem poucos veículos: até `INLINE` ids ficam
//! no próprio registro (32 bytes, meia linha de cache), sem o salto até o heap de um `Vec` por aresta. Passando disso,
//! a lista vai para um `Vec` e fica nele até esvaziar.

const INLINE: usize = 5;

#[derive(Clone, Default)]
#[repr(align(32))]
pub struct EdgeList {
    big: Option<Box<Vec<u32>>>,
    n: u32,
    ids: [u32; INLINE],
}

impl std::ops::Deref for EdgeList {
    type Target = [u32];
    #[inline(always)]
    fn deref(&self) -> &[u32] {
        match &self.big {
            None => &self.ids[..self.n as usize],
            Some(v) => v,
        }
    }
}

impl<'a> IntoIterator for &'a EdgeList {
    type Item = &'a u32;
    type IntoIter = std::slice::Iter<'a, u32>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl EdgeList {
    pub fn insert(&mut self, pos: usize, id: u32) {
        let n = self.n as usize;
        if let Some(v) = &mut self.big {
            v.insert(pos, id);
        } else if n < INLINE {
            self.ids.copy_within(pos..n, pos + 1);
            self.ids[pos] = id;
            self.n += 1;
        } else {
            let mut v = Vec::with_capacity(2 * INLINE + 2);
            v.extend_from_slice(&self.ids);
            v.insert(pos, id);
            self.big = Some(Box::new(v));
        }
    }

    pub fn remove(&mut self, pos: usize) {
        if let Some(v) = &mut self.big {
            v.remove(pos);
            if v.is_empty() {
                self.big = None;
                self.n = 0;
            }
        } else {
            let n = self.n as usize;
            self.ids.copy_within(pos + 1..n, pos);
            self.n -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mesmo conteúdo de um `Vec` numa sequência de inserções e remoções que cruza o limite nos dois sentidos.
    #[test]
    fn edge_list_matches_vec() {
        assert_eq!(std::mem::size_of::<EdgeList>(), 32);
        let (mut a, mut b) = (EdgeList::default(), Vec::new());
        let mut x = 7u32;
        for k in 0..20_000u32 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = (x >> 8) as usize;
            // cresce e esvazia em ondas de até ~14 veículos
            if b.is_empty() || (b.len() < 14 && (r / 64) % 5 < if k / 50 % 2 == 0 { 4 } else { 1 }) {
                let p = r % (b.len() + 1);
                a.insert(p, k);
                b.insert(p, k);
            } else {
                let p = r % b.len();
                a.remove(p);
                b.remove(p);
            }
            assert_eq!(&a[..], &b[..]);
        }
    }
}
