//! Registros compactos do passo: o que é lido por veículo e por aresta a cada passo fica junto, em linhas de cache de
//! 64 bytes. Com ~15 mil veículos o passo era limitado por faltas de cache (um vetor por campo = uma falta por campo
//! lido de cada vizinho), não por cálculo. Só muda onde os valores ficam, não as contas.

use super::*;

/// Lista curta de veículos de uma aresta, ordenada por `s`. Até `VL_INL` ids ficam dentro da própria estrutura (quase
/// todas as arestas); acima disso, num vetor à parte. Lê-se como fatia (`Deref`).
const VL_INL: usize = 5;
#[derive(Clone, Default)]
pub(super) struct VehList {
    n: u32,
    inl: [u32; VL_INL],
    /// lista inteira quando não cabe em `inl` (volta para `inl` quando cai a `VL_INL - 2`, para não alternar à toa)
    more: Option<Box<Vec<u32>>>,
}

impl std::ops::Deref for VehList {
    type Target = [u32];
    #[inline]
    fn deref(&self) -> &[u32] {
        match &self.more {
            None => &self.inl[..self.n as usize],
            Some(v) => v,
        }
    }
}

impl VehList {
    pub fn insert(&mut self, pos: usize, id: u32) {
        if let Some(v) = &mut self.more {
            v.insert(pos, id);
            return;
        }
        let n = self.n as usize;
        if n < VL_INL {
            self.inl.copy_within(pos..n, pos + 1);
            self.inl[pos] = id;
            self.n += 1;
        } else {
            let mut v = Vec::with_capacity(2 * VL_INL + 2);
            v.extend_from_slice(&self.inl);
            v.insert(pos, id);
            self.more = Some(Box::new(v));
        }
    }

    pub fn remove(&mut self, pos: usize) {
        if let Some(v) = &mut self.more {
            v.remove(pos);
            if v.len() <= VL_INL - 2 {
                self.n = v.len() as u32;
                self.inl[..v.len()].copy_from_slice(v);
                self.more = None;
            }
            return;
        }
        let n = self.n as usize;
        self.inl.copy_within(pos + 1..n, pos);
        self.n -= 1;
    }
}

/// Aresta (faixa ou conversão): lista de veículos e o que os vizinhos leem dela. Alguns campos têm um sentido na faixa
/// e outro na conversão, para caber numa linha de cache.
#[derive(Clone, Default)]
#[repr(C, align(64))]
pub(super) struct EdgeHot {
    pub list: VehList,
    pub len: f32,
    /// faixa: velocidade livre; conversão: velocidade da curva (`ConnRt::vturn`)
    pub vmax: f32,
    /// conversão: velocidade livre da faixa de origem
    pub vfrom: f32,
    /// faixa: nó de chegada; conversão: faixa de destino
    pub to: u32,
    /// faixa: ponta de chegada (`end_id`); conversão: faixa de origem
    pub from: u32,
    /// faixa: trecho direcionado (`dirseg`); conversão: nó
    pub node: u32,
    /// faixa: primeira faixa do mesmo trecho e sentido (`lanes_of`); conversão: início dos conflitos em `conf_flat`
    /// (`u32::MAX` = ainda não calculados)
    pub a: u32,
    /// faixa: quantas faixas há no trecho e sentido; conversão: quantos conflitos
    pub n: u16,
    /// `EF_*`
    pub fl: u16,
}

/// faixa de contramão / exclusiva de ônibus / com placa "Pare" / com faixa de contramão ao lado (`contra_by`)
pub(super) const EF_CONTRA: u16 = 1;
pub(super) const EF_BUS: u16 = 2;
pub(super) const EF_STOP: u16 = 4;
pub(super) const EF_BY: u16 = 8;
/// conversão: outra conversão do mesmo nó, vinda de outra faixa, chega à mesma faixa de saída
pub(super) const EF_RIVAL: u16 = 16;
/// conversão: a faixa de saída tem 30 m ou mais (não é "curta" para a antecipação do nó seguinte)
pub(super) const EF_TO_LONG: u16 = 32;

/// Veículo: campos lidos a cada passo, dele e dos vizinhos (significado de cada um em `Sim`).
#[derive(Clone, Copy)]
#[repr(C, align(64))]
pub(super) struct VehHot {
    pub s: f32,
    pub v: f32,
    pub vlen: f32,
    pub wait: f32,
    pub edge: u32,
    pub choice: u32,
    pub acc: f32,
    pub vfac: f32,
    pub tgap: f32,
    pub amax: f32,
    pub bcomf: f32,
    pub cool: f32,
    /// deslocamento lateral que falta desfazer (troca de faixa, corredor, baia)
    pub lat: f32,
    /// ônibus de linha: plano (`NONE` = não é)
    pub route: u32,
    pub kind: u8,
    /// por que a última tentativa de troca de faixa falhou (0 = nenhuma; ver `try_change`)
    pub lc_why: u8,
    /// carro da parcela que para no ponto: 0 não, 1 vai parar, 2 já parou
    pub stop_car: u8,
    /// comportamentos por parcela da moto (`MB_*`); 0 para carros e ônibus
    pub moto_beh: u8,
    /// decisão de entrada em cruzamento reaproveitada por 1 passo (reavaliada a cada 2)
    pub enter_ok: bool,
    /// primeiro da faixa retido na linha por um nó logo adiante (`ahead_stop_at`), mesmo com `enter_ok`
    pub ahead_held: bool,
    /// parado neste passo por um ponto de conflito ocupado (para `Stats::box_wait_s`)
    pub held_box: bool,
    /// a troca de faixa pendente é obrigatória (rota), não por conforto
    pub mand: bool,
}

/// Veículo: campos lidos com menos frequência (rota, troca de faixa, parada).
#[derive(Clone, Copy)]
#[repr(C, align(64))]
pub(super) struct VehExt {
    /// destino (índice em `targets`), fixo da origem ao fim da viagem, e semente da percepção
    pub tgt: u32,
    pub pseed: u32,
    /// ônibus de linha: passo do plano e próxima parada
    pub bstep: u32,
    pub bstop: u32,
    /// seta ligada para trocar de faixa: faixa de destino e instante em que foi acionada (CTB arts. 34 e 35)
    pub blink_to: u32,
    pub blink_t: f32,
    /// corredor em que a moto está (`NONE` = numa faixa; `edge` segue sendo a faixa de referência)
    pub corr: u32,
    /// ônibus fora da faixa, numa baia (parada + 1; 0 = não): não está na lista da faixa, não anda, não troca de faixa
    pub in_bay: u32,
    /// conversão (+1) em que o veículo saiu de um impasse por ocupação: mantém a decisão depois de arrancar
    pub occ_go: u32,
    /// faixa (+1) em que o veículo decidiu seguir no amarelo por não conseguir parar; vale no início do vermelho
    pub amber_go: u32,
    /// faixa (+1) em cuja linha de "Pare" o veículo já parou
    pub stop_ok: u32,
    /// embarque restante (s) e ponto escolhido (carro)
    pub dwell: f32,
    pub stop_at: f32,
    pub dest: u16,
    pub origin: u16,
    /// segue o tempo real (árvores recalculadas) ou o de fluxo livre
    pub app: bool,
    pub bus_lane_ok: bool,
    pub rule_breaker: bool,
    /// motorista que "fecha o cruzamento" (ver `SimParams::box_block_pct`)
    pub box_blocker: bool,
    /// já saiu da faixa onde nasceu
    pub left_gate: bool,
}

pub(super) const VEH_NEW: VehHot = VehHot {
    s: 0.0, v: 0.0, vlen: 0.0, wait: 0.0, edge: 0, choice: NONE, acc: 0.0, vfac: 0.0, tgap: 0.0, amax: 0.0, bcomf: 0.0, cool: 0.0, lat: 0.0,
    route: NONE, kind: 0, lc_why: 0, stop_car: 0, moto_beh: 0, enter_ok: false, ahead_held: false, held_box: false, mand: false,
};
pub(super) const VEX_NEW: VehExt = VehExt {
    tgt: 0, pseed: 0, bstep: 0, bstop: 0, blink_to: NONE, blink_t: 0.0, corr: NONE, in_bay: 0, occ_go: 0, amber_go: 0, stop_ok: 0, dwell: 0.0,
    stop_at: f32::NAN, dest: 0, origin: 0, app: false, bus_lane_ok: false, rule_breaker: false, box_blocker: false, left_gate: false,
};

const _: () = assert!(std::mem::size_of::<EdgeHot>() == 64 && std::mem::size_of::<VehHot>() == 64 && std::mem::size_of::<VehExt>() == 64);

#[cfg(test)]
#[test]
fn veh_list_matches_vec() {
    let (mut a, mut b, mut r) = (VehList::default(), Vec::new(), Rng::new(7));
    for k in 0..200_000u32 {
        // oscila em volta do limite de `inl`
        if b.is_empty() || (b.len() < 12 && r.f() < 0.5) {
            let p = r.below(b.len() + 1);
            a.insert(p, k);
            b.insert(p, k);
        } else {
            let p = r.below(b.len());
            a.remove(p);
            b.remove(p);
        }
        assert_eq!(&a[..], &b[..]);
    }
}
