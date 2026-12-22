//! Corredor de motos (versão 2, fase 8): faixa virtual entre duas faixas vizinhas do mesmo sentido, só para motos.
//!
//! O modelo continua de fila única: a moto no corredor `c` (entre as faixas `c` e `c + 1`) sai da lista da faixa
//! (`eh[e].list`) e entra na lista do corredor (`corr_veh[c]`), ordenada por `s`. `edge[i]` segue sendo uma das duas
//! faixas (a "de referência", a de menor custo até o destino): dá a conversão, a velocidade livre, a retenção e as
//! métricas. Os carros não a veem como líder (ela passa ao lado), mas não trocam de faixa por cima dela
//! (`corr_blocks`), e ela não passa por quem invade o corredor (carro no meio de uma troca, ônibus em faixa estreita).
//!
//! Entra quando o fluxo das duas faixas ao lado está lento (`CORR_VMAX`), sai quando ele anda (`CORR_VOUT`), quando a
//! rota pede outra faixa ou antes de um nó sem semáforo. Em nó com semáforo vai até a linha, à frente do primeiro carro,
//! e entra direto na conversão da faixa de referência quando `may_enter` libera.

use super::*;


impl Sim {
    /// Limites do corredor da moto `i`: a parcela "corredor rápido" (`MB_FAST`, fase 9) entra com o trânsito a até
    /// 40 km/h, só volta acima de 60 km/h e anda até 25 km/h acima do fluxo; as demais seguem os da fase 8.
    fn corr_vmax(&self, i: usize) -> f32 {
        if self.veh[i].moto_beh & MB_FAST != 0 { CORR_VMAX_FAST } else { CORR_VMAX }
    }
    fn corr_vout(&self, i: usize) -> f32 {
        if self.veh[i].moto_beh & MB_FAST != 0 { CORR_VOUT_FAST } else { CORR_VOUT }
    }
    fn corr_dv(&self, i: usize) -> f32 {
        if self.veh[i].moto_beh & MB_FAST != 0 { CORR_DV_FAST } else { CORR_DV }
    }

    /// Eixo do corredor `c` (deslocamento lateral, no sistema do trecho, como `LaneRt::off`).
    pub(super) fn corr_mid(&self, c: usize) -> f32 {
        0.5 * (self.lanes[c].off + self.lanes[c + 1].off)
    }

    pub(super) fn corr_insert(&mut self, c: usize, id: usize) {
        let s = self.veh[id].s;
        let list = &self.corr_veh[c];
        let pos = list.partition_point(|&j| self.veh[j as usize].s < s);
        self.corr_veh[c].insert(pos, id as u32);
        self.corr_bits[c / 64] |= 1 << (c % 64);
        self.vex[id].corr = c as u32;
    }

    /// Tira a moto `id` do corredor em que está.
    pub(super) fn corr_unlink(&mut self, id: usize) {
        let c = self.vex[id].corr as usize;
        let list = &mut self.corr_veh[c];
        let p = list.iter().position(|&x| x as usize == id).unwrap();
        list.remove(p);
        if list.is_empty() {
            self.corr_bits[c / 64] &= !(1 << (c % 64));
        }
        self.vex[id].corr = NONE;
    }

    /// Corredores ocupados, em ordem.
    pub(super) fn corr_active(&self, out: &mut Vec<u32>) {
        out.clear();
        for (w, &bits) in self.corr_bits.iter().enumerate() {
            let mut b = bits;
            while b != 0 {
                out.push((w * 64) as u32 + b.trailing_zeros());
                b &= b - 1;
            }
        }
    }

    /// O veículo `j` (numa faixa) tem a carroceria dentro do corredor `c`, ou vai passar por ele no resto da troca de
    /// faixa (o deslocamento `lat` vai a zero, do lugar desenhado até o centro da faixa)?
    fn intrudes(&self, j: usize, c: usize) -> bool {
        self.intrudes_at(j, c, 0.0)
    }

    /// Idem, para uma moto do corredor que ainda está chegando ao eixo dele (deslocamento `mlat`).
    fn intrudes_at(&self, j: usize, c: usize, mlat: f32) -> bool {
        let l = self.veh[j].edge as usize;
        let (a, b) = (self.lanes[l].off + self.veh[j].lat, self.lanes[l].off);
        let (lo, hi) = (a.min(b), a.max(b));
        let m = self.corr_mid(c);
        let (mlo, mhi) = ((m + mlat).min(m), (m + mlat).max(m));
        let d = if mhi < lo { lo - mhi } else if mlo > hi { mlo - hi } else { 0.0 };
        d < half_w(self.veh[j].kind) + half_w(KIND_MOTO)
    }

    /// Há moto num corredor ao lado da faixa `e`?
    pub(super) fn corr_beside(&self, e: usize) -> bool {
        // só há moto onde `corr_ok`; os bits evitam tocar nas listas
        let on = |c: usize| self.corr_bits[c / 64] & (1 << (c % 64)) != 0;
        (e > 0 && on(e - 1)) || on(e)
    }

    /// Há moto de um corredor ao lado da faixa `e` ainda saindo dela de lado (`lat`) com a carroceria entre `a` e `b`?
    pub(super) fn corr_sliding_in(&self, e: usize, a: f32, b: f32) -> bool {
        [e.wrapping_sub(1), e].iter().any(|&c| {
            c < self.nl && self.corr_ok[c] && self.corr_veh[c].iter().any(|&m| {
                let m = m as usize;
                self.veh[m].lat != 0.0 && self.veh[m].s > a && self.veh[m].s - self.veh[m].vlen < b
            })
        })
    }

    /// Moto de um corredor ao lado da faixa `e` que ainda ocupa a faixa (entrando no corredor, com `lat`), à frente do
    /// veículo `i` (com a frente em `s` nas coordenadas da faixa; negativo = ainda na conversão que chega a ela): líder
    /// dele até ela sair de lado.
    pub(super) fn corr_lane_intruder(&self, e: usize, i: usize, s: f32) -> Option<(f32, f32)> {
        let mut best = None;
        for c in [e.wrapping_sub(1), e] {
            if c >= self.nl || !self.corr_ok[c] {
                continue;
            }
            for &m in &self.corr_veh[c] {
                let m = m as usize;
                // o veículo `i` deslizando numa troca de faixa (só se já está na faixa) ou a moto chegando ao corredor
                let li = if s >= 0.0 && self.veh[i].edge as usize == e { self.veh[i].lat } else { 0.0 };
                if (self.veh[m].lat == 0.0 && li == 0.0) || self.veh[m].s <= s {
                    continue;
                }
                let off = self.lanes[e].off;
                let (lo, hi) = ((off + li).min(off), (off + li).max(off));
                let mid = self.corr_mid(c);
                let (mlo, mhi) = ((mid + self.veh[m].lat).min(mid), (mid + self.veh[m].lat).max(mid));
                let d = if mhi < lo { lo - mhi } else if mlo > hi { mlo - hi } else { 0.0 };
                if d < half_w(self.veh[i].kind) + half_w(KIND_MOTO) {
                    best = min_lead(best, Some(((self.veh[m].s - self.veh[m].vlen - s).max(0.1), self.veh[m].v)));
                }
            }
        }
        best
    }

    /// Velocidade do trânsito ao lado do ponto `s` do corredor `c`: a maior entre as duas faixas, cada uma dada pelo
    /// primeiro veículo ao lado ou à frente (até `CORR_LOOK`); faixa vazia = velocidade livre dela.
    pub(super) fn corr_flow(&self, c: usize, s: f32) -> f32 {
        let mut v = 0.0f32;
        for l in [c, c + 1] {
            let list = &self.eh[l].list;
            let p = list.partition_point(|&j| self.veh[j as usize].s < s - 3.0);
            let vl = match list.get(p) {
                Some(&j) if self.veh[j as usize].s - s < CORR_LOOK => self.veh[j as usize].v,
                _ => self.eh[l].vmax,
            };
            v = v.max(vl);
        }
        v
    }

    /// Quem invade o corredor `c` à frente da moto `i` (ou ao lado dela): líder (folga, velocidade).
    fn corr_intruder(&self, c: usize, i: usize) -> Option<(f32, f32)> {
        let s = self.veh[i].s;
        let mut best = None;
        for l in [c, c + 1] {
            let list = &self.eh[l].list;
            let p = list.partition_point(|&j| self.veh[j as usize].s < s);
            for &j in &list[p..] {
                let j = j as usize;
                let gap = self.veh[j].s - self.veh[j].vlen - s;
                if gap > CORR_LOOK {
                    break;
                }
                if self.intrudes_at(j, c, self.veh[i].lat) {
                    best = min_lead(best, Some((gap.max(0.1), self.veh[j].v)));
                    break;
                }
            }
        }
        best
    }

    /// Cabe uma moto de comprimento `len` com a frente em `s` no corredor `c`? (folga para as motos do corredor e
    /// ninguém invadindo o corredor ao lado dela)
    fn corr_room(&self, c: usize, s: f32, len: f32, skip: usize) -> bool {
        let list = &self.corr_veh[c];
        let p = list.partition_point(|&j| self.veh[j as usize].s < s);
        if let Some(&j) = list[p..].iter().find(|&&j| j as usize != skip) {
            let j = j as usize;
            if self.veh[j].s - self.veh[j].vlen - s < 1.0 {
                return false;
            }
        }
        if let Some(&f) = list[..p].iter().rev().find(|&&j| j as usize != skip) {
            let f = f as usize;
            if s - len - self.veh[f].s < 1.0 + 0.5 * self.veh[f].v {
                return false;
            }
        }
        for l in [c, c + 1] {
            let list = &self.eh[l].list;
            let p = list.partition_point(|&j| self.veh[j as usize].s < s - len - 1.0);
            for &j in &list[p..] {
                let j = j as usize;
                if self.veh[j].s - self.veh[j].vlen > s + 1.0 {
                    break;
                }
                if j != skip && self.intrudes(j, c) {
                    return false;
                }
            }
        }
        true
    }

    /// Há moto no corredor `c` na extensão de quem troca de faixa por cima dele (frente em `s`, comprimento `len`,
    /// velocidade `v`)? Conta o quanto cada um avança em relação ao outro enquanto a carroceria atravessa o corredor
    /// (`CORR_SLIDE` s): a moto que vem atrás mais rápido e a que está logo à frente de quem vem mais rápido.
    pub(super) fn corr_blocks(&self, c: usize, s: f32, len: f32, v: f32) -> bool {
        self.corr_veh[c].iter().any(|&m| {
            let m = m as usize;
            let dv = v - self.veh[m].v;
            self.veh[m].s > s - len - 1.0 - CORR_SLIDE * (-dv).max(0.0) && self.veh[m].s - self.veh[m].vlen < s + 1.0 + CORR_SLIDE * dv.max(0.0)
        })
    }

    /// A ponta da faixa `e` deixa a moto chegar à linha pelo corredor (semáforo, ou saída da rede)?
    fn corr_to_line(&self, i: usize, e: usize) -> bool {
        self.end_sig[self.eh[e].from as usize] || self.veh[i].choice == SINK
    }

    /// Moto numa faixa: entra num dos corredores dela (`e - 1|e` ou `e|e + 1`) se o trânsito ao lado está lento e uma
    /// das duas faixas serve à rota (`own` = custo de ficar na faixa atual). Sem vão nos carros: passa ao lado.
    pub(super) fn try_corridor(&mut self, i: usize, own: f32) -> bool {
        let e = self.veh[i].edge as usize;
        let s = self.veh[i].s;
        let rest = self.eh[e].len - s;
        let need = self.veh[i].vlen + 3.0 + if self.corr_to_line(i, e) { 0.0 } else { CORR_END_FREE + 40.0 };
        // nos primeiros metros da faixa chegam veículos da conversão e nascem os da zona: entra mais adiante
        if rest < need || s < self.veh[i].vlen + 8.0 || self.vex[i].dwell > 0.0 || self.veh[i].lat.abs() > 0.5 {
            return false;
        }
        let drv = self.drv(i);
        let mut best: Option<(f32, usize, usize)> = None;
        for c in [e.wrapping_sub(1), e] {
            if c >= self.nl || !self.corr_ok[c] || self.corr_flow(c, s) >= self.corr_vmax(i) {
                continue;
            }
            // motos já no corredor à frente (fila única até a linha): espalha entre os dois corredores da faixa
            let ahead = {
                let list = &self.corr_veh[c];
                let p = list.partition_point(|&j| self.veh[j as usize].s < s);
                list[p..].iter().take_while(|&&j| self.veh[j as usize].s - s < 100.0).count() as f32
            };
            for h in [c, c + 1] {
                let k = if h == e { own } else { self.stay_cost_of(i, drv, h).0 };
                let kq = k + CORR_QUEUE_S * ahead;
                if k.is_finite() && (!own.is_finite() || k <= own + 5.0) && best.map_or(true, |b| kq < b.0) {
                    best = Some((kq, c, h));
                }
            }
        }
        let Some((_, c, h)) = best else { return false };
        if !self.corr_room(c, s, self.veh[i].vlen, i) {
            return false;
        }
        let old = self.lanes[e].off;
        self.unlink(e, i);
        self.veh[i].edge = h as u32;
        self.corr_insert(c, i);
        self.veh[i].lat += old - self.corr_mid(c);
        self.vex[i].blink_to = NONE;
        self.veh[i].mand = false;
        self.vex[i].stop_at = f32::NAN;
        if h != e {
            self.t_due[i] = self.time as f32 + self.free_left(h, s);
        }
        self.choose_conn(i);
        self.stats.corridor_entries += 1;
        true
    }

    /// Volta do corredor para a faixa `to` (uma das duas), se cabe sem sobrepor e sem freada forte de quem vem atrás.
    /// Voluntária (o trânsito voltou a andar): com o vão de uma troca de faixa comum e sem fazer ninguém frear além do
    /// confortável; obrigatória (rota, fim do corredor): basta caber, com freada de até `MOBIL_SAFE` atrás.
    fn corr_exit(&mut self, i: usize, to: usize, forced: bool) -> bool {
        if self.contra_by[to] != NONE && self.contra_busy(to) {
            return false; // moto na contramão ao lado da faixa (fase 9)
        }
        let s = self.veh[i].s;
        let list = &self.eh[to].list;
        let p = list.partition_point(|&j| self.veh[j as usize].s < s);
        if let Some(&j) = list.get(p) {
            let j = j as usize;
            let need = if forced { 1.0 } else { 2.0 + 0.4 * self.veh[i].v };
            if self.veh[j].s - self.veh[j].vlen - s < need {
                return false;
            }
        }
        if p > 0 {
            let f = list[p - 1] as usize;
            let gap = s - self.veh[i].vlen - self.veh[f].s;
            // obrigatória com quem vem atrás parado: basta caber (ninguém precisa frear)
            if forced && self.veh[f].v < 0.5 {
                if gap < MIN_GAP {
                    return false;
                }
            } else {
                let (need, brake) = if forced { (1.0, MOBIL_SAFE) } else { (2.0 + 0.9 * self.veh[f].v, 1.0) };
                if gap < need || self.idm(f, Some((gap, self.veh[i].v))) < -brake {
                    return false;
                }
            }
        }
        let c = self.vex[i].corr as usize;
        let mid = self.corr_mid(c);
        self.corr_unlink(i);
        self.veh[i].mand = false;
        self.vex[i].blink_to = NONE;
        let e = self.veh[i].edge as usize;
        self.veh[i].edge = to as u32;
        self.insert_sorted(to as u32, i);
        self.veh[i].lat += mid - self.lanes[to].off;
        self.vex[i].stop_at = f32::NAN;
        if to != e {
            self.t_due[i] = self.time as f32 + self.free_left(to, s);
        }
        self.choose_conn(i);
        true
    }

    /// Moto no corredor (no lugar da troca de faixa): troca a faixa de referência entre as duas, ou sai do corredor
    /// quando o trânsito anda, quando a rota pede uma faixa fora do par ou antes de um nó sem semáforo.
    pub(super) fn corr_update(&mut self, i: usize) {
        let elapsed = self.time as f32 - self.t_spawn[i];
        if elapsed > (6.0 * self.t_free[i]).max(1800.0) {
            self.stats.lost += 1;
            self.remove_vehicle(i);
            return;
        }
        let c = self.vex[i].corr as usize;
        let drv = self.drv(i);
        let (ca, cb) = (self.stay_cost_of(i, drv, c).0, self.stay_cost_of(i, drv, c + 1).0);
        let e = self.veh[i].edge as usize;
        let (own, other, oc) = if e == c { (ca, c + 1, cb) } else { (cb, c, ca) };
        if oc + 2.0 < own || (!own.is_finite() && oc.is_finite()) {
            self.veh[i].edge = other as u32;
            self.t_due[i] = self.time as f32 + self.free_left(other, self.veh[i].s);
            self.choose_conn(i);
        }
        let home = self.veh[i].edge as usize;
        let hc = ca.min(cb);
        let s = self.veh[i].s;
        let rest = self.eh[home].len - s;
        // rota: melhor faixa fora do par (com o custo de trocar até ela)
        let (lo, hi) = self.lanes_of(home);
        let w = self.lane_w[home];
        let mut side: Option<(f32, usize)> = None;
        for l in lo..hi {
            if l == c || l == c + 1 || !self.compatible(i, l) {
                continue;
            }
            let d = if l < c { c - l } else { l - (c + 1) };
            let k = self.stay_cost_of(i, drv, l).0 + w * d as f32 * self.lc_mul(l);
            if side.map_or(true, |x| k < x.0) {
                side = Some((k, l));
            }
        }
        let route_out = match side {
            Some((k, _)) => k.is_finite() && (!hc.is_finite() || k + 10.0 < hc),
            None => !hc.is_finite(),
        };
        let st = self.end_state[self.eh[home].from as usize];
        let at_light = self.corr_to_line(i, home) && rest < 40.0 && (st == 1 || st == 2);
        let flowing = !at_light && self.corr_flow(c, s) > self.corr_vout(i);
        let free_end = !self.corr_to_line(i, home) && rest < CORR_END_FREE + 40.0;
        if !(route_out || flowing || free_end) {
            self.veh[i].mand = false;
            self.vex[i].blink_to = NONE;
            self.veh[i].cool = 0.6;
            return;
        }
        let first = match side {
            Some((_, l)) if route_out => if l < c { c } else { c + 1 },
            _ => home,
        };
        let second = if first == c { c + 1 } else { c };
        let forced = route_out || free_end;
        let ok = self.corr_exit(i, first, forced) || self.corr_exit(i, second, forced);
        if !ok && forced {
            // pede passagem (seta): quem vem logo atrás na faixa pode ceder (`courtesy`), como na troca obrigatória
            if self.vex[i].blink_to != first as u32 || self.time as f32 - self.vex[i].blink_t > 8.0 {
                self.vex[i].blink_t = self.time as f32;
            }
            self.vex[i].blink_to = first as u32;
            self.veh[i].mand = true;
        }
        self.veh[i].cool = if ok { 2.0 } else { 0.4 };
    }

    /// Líder de quem é a primeira moto do corredor (faixa de referência `e`).
    fn corr_front_lead(&mut self, net: &Net, i: usize, e: usize) -> Option<(f32, f32)> {
        let rest = self.eh[e].len - self.veh[i].s;
        if !self.corr_to_line(i, e) {
            // nó sem semáforo: o corredor acaba antes dele e a moto volta para uma faixa (`corr_update`). Com a saída
            // pedida (seta) e sem vão ao lado (carros parados a 2 m, menos que uma moto), avança até a linha: passa à
            // frente de quem está ao lado e entra na faixa quando o primeiro sai; parada antes, ficava presa
            self.veh[i].enter_ok = false;
            let end = if self.veh[i].mand { 0.5 } else { CORR_END_FREE };
            return Some(((rest - end).max(0.0), 0.0));
        }
        let mut lead = self.lane_end_lead(net, i, e, true);
        // retida na linha: a moto para com a frente nela (o carro para `s0` = 2 m antes), à frente do primeiro carro
        if let Some(l) = lead {
            if l.1 == 0.0 && (l.0 - rest.max(0.0)).abs() < 0.01 {
                lead = Some((l.0 + 0.8, 0.0));
            }
        }
        // ainda não dá para passar a linha (conversão cheia, carro arrancando ao lado): para nela
        if rest < 12.0 && self.veh[i].enter_ok && self.corr_pick(i, false).is_none() {
            lead = min_lead(lead, Some((rest.max(0.0) + 0.8, 0.0)));
        }
        // carro da faixa de referência andando à frente dela, perto da linha: ele entra primeiro
        if rest < 15.0 {
            if let Some(&j) = self.eh[e].list.last() {
                let j = j as usize;
                if self.veh[j].v > 1.0 && self.veh[j].s > self.veh[i].s {
                    // atrás dele, segue-o; ao lado dele, espera na linha que ele passe
                    let g = self.veh[j].s - self.veh[j].vlen - self.veh[i].s;
                    lead = min_lead(lead, Some(if g > 0.0 { (g, self.veh[j].v) } else { (rest.max(0.0) + 0.8, 0.0) }));
                }
            }
        }
        lead
    }

    /// Acelerações das motos no corredor (passo 1, depois das faixas).
    pub(super) fn corridor_accels(&mut self, net: &Net, act: &[u32]) {
        let dt = self.dt as f64;
        for &c in act {
            let c = c as usize;
            let len = self.corr_veh[c].len();
            for k in 0..len {
                let i = self.corr_veh[c][k] as usize;
                let e = self.veh[i].edge as usize;
                self.stats.corridor_s += dt;
                let front = k + 1 == len;
                let mut lead = if !front {
                    let j = self.corr_veh[c][k + 1] as usize;
                    Some((self.veh[j].s - self.veh[j].vlen - self.veh[i].s, self.veh[j].v))
                } else {
                    self.corr_front_lead(net, i, e)
                };
                lead = min_lead(lead, self.corr_intruder(c, i));
                let rest = self.eh[e].len - self.veh[i].s;
                self.veh[i].held_box = false;
                let cc = self.veh[i].choice;
                if front && self.veh[i].enter_ok && cc != NONE && cc != SINK && rest < 40.0 {
                    let o = self.occ_obstacle(net, i, cc, -rest);
                    if o.is_none() && self.occ_skipped {
                        self.vex[i].occ_go = cc + 1;
                    }
                    if let Some(o) = o {
                        self.veh[i].held_box = true;
                        lead = min_lead(lead, Some((o.0, o.1)));
                    }
                }
                let v = self.veh[i].v;
                let v0 = self.desired_speed(i).min(self.corr_flow(c, self.veh[i].s) + self.corr_dv(i)).max(0.5);
                let (a_max, b, t) = (self.veh[i].amax, self.veh[i].bcomf, self.veh[i].tgap);
                let mut x = 1.0 - (v / v0).powi(4);
                if let Some((gap, vl)) = lead {
                    let s_star = 1.0 + (v * t + v * (v - vl) / (2.0 * (a_max * b).sqrt())).max(0.0);
                    x -= (s_star / gap.max(0.1)).powi(2);
                }
                let mut a = (a_max * x).clamp(-9.0, a_max);
                if cc != NONE && cc != SINK {
                    let vt = self.conns[cc as usize - self.nl].vturn;
                    if v > vt {
                        let need = (v * v - vt * vt) / (2.0 * rest.max(0.5));
                        if need > 0.6 * b {
                            a = a.min(-need.min(9.0));
                        }
                    }
                }
                if a < -HARSH && self.veh[i].acc >= -HARSH {
                    self.stats.harsh_brakes += 1;
                }
                self.veh[i].acc = a;
            }
        }
    }

    /// Folga mínima entre motos consecutivas de cada corredor.
    pub(super) fn corridor_gaps(&mut self, act: &[u32]) {
        for &c in act {
            let c = c as usize;
            let len = self.corr_veh[c].len();
            if len < 2 {
                continue;
            }
            for k in (0..len - 1).rev() {
                let (a, b) = (self.corr_veh[c][k] as usize, self.corr_veh[c][k + 1] as usize);
                let limit = self.veh[b].s - self.veh[b].vlen - MIN_GAP;
                if self.veh[a].s > limit {
                    self.veh[a].s = limit.max(self.veh[a].s - 5.0);
                    self.veh[a].v = self.veh[a].v.min(self.veh[b].v);
                }
            }
        }
    }

    /// Por qual das duas faixas do corredor a moto `i` pode passar a linha agora: (faixa, conversão). A conversão
    /// precisa ter lugar e o primeiro carro da faixa estar parado (a moto sai na frente dele) ou atrás da moto com
    /// distância para frear sem susto (`MOBIL_SAFE`).
    /// `rolling`: a moto já arrancou para a linha (decidiu com o carro parado); basta que ele ainda esteja devagar e
    /// atrás da frente dela.
    pub(super) fn corr_pick(&self, i: usize, rolling: bool) -> Option<(usize, u32)> {
        let home = self.veh[i].edge as usize;
        if !self.corr_to_line(i, home) || self.veh[i].choice == NONE {
            return None;
        }
        if self.veh[i].choice == SINK {
            return Some((home, SINK));
        }
        let c = self.vex[i].corr as usize;
        let other = if home == c { c + 1 } else { c };
        let over = (self.veh[i].s - self.eh[home].len).max(0.0);
        let drv = self.drv(i);
        let hc = self.stay_cost_of(i, drv, home).0;
        // começo do verde (ou ponta sem semáforo, saída da rede): quem estava parado na linha sai na frente do carro
        let head = self.green_age[self.eh[home].from as usize] < CORR_GREEN_HEAD;
        // das duas faixas, a de conversão mais livre (as motos da fila do corredor saem alternando entre elas)
        let mut best: Option<(f32, usize, u32)> = None;
        for l in [home, other] {
            let cc = if l == home {
                self.veh[i].choice
            } else {
                let (k, cc) = self.stay_cost_of(i, drv, l);
                if !k.is_finite() || k > hc + 5.0 || cc == NONE || cc == SINK {
                    continue;
                }
                cc
            };
            let room = self.eh[cc as usize].list.first().map_or(f32::INFINITY, |&j| self.veh[j as usize].s - self.veh[j as usize].vlen);
            let car = self.eh[l].list.last().map_or(true, |&j| {
                let j = j as usize;
                let gap = self.veh[i].s - self.veh[i].vlen - self.veh[j].s;
                // parado, ou arrancando devagar com a moto já à frente dele (ele cede), ou atrás com distância para frear
                (head && self.veh[j].v < 0.5)
                    || (rolling && self.veh[j].v < 2.0 && self.veh[j].s < self.veh[i].s - 0.5)
                    || (gap > MIN_GAP && self.idm(j, Some((gap, self.veh[i].v.max(self.veh[j].v)))) >= -CORR_CUT_BRAKE)
            });
            if room >= over + MIN_GAP && car && best.map_or(true, |b| room > b.0 + 0.5) {
                best = Some((room, l, cc));
            }
        }
        best.map(|b| (b.1, b.2))
    }

    /// Moto no corredor chegou ao fim da faixa de referência: entra direto na conversão de uma das duas faixas
    /// (`corr_pick`; de volta à lista da faixa, só para a passagem de `advance`); senão espera na linha.
    pub(super) fn corr_to_conn(&mut self, i: usize) -> bool {
        let Some((l, cc)) = self.corr_pick(i, true) else {
            let len = self.eh[self.veh[i].edge as usize].len;
            self.veh[i].s = len - 0.01;
            self.veh[i].v = 0.0;
            return false;
        };
        let c = self.vex[i].corr as usize;
        // a moto segue desenhada onde está (`advance` passa o deslocamento ao sistema da conversão)
        self.veh[i].lat += self.corr_mid(c) - self.lanes[l].off;
        self.corr_unlink(i);
        if l != self.veh[i].edge as usize {
            self.veh[i].s += self.eh[l].len - self.eh[self.veh[i].edge as usize].len;
            self.veh[i].edge = l as u32;
        }
        self.veh[i].choice = cc;
        self.insert_sorted(l as u32, i);
        true
    }

    /// Diagnóstico (testes): pares (moto no corredor, veículo numa faixa ao lado) com as carrocerias sobrepostas.
    pub fn corridor_conflicts(&self) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        let mut act = Vec::new();
        self.corr_active(&mut act);
        for &c in &act {
            let c = c as usize;
            for &m in &self.corr_veh[c] {
                let m = m as usize;
                for l in [c, c + 1] {
                    for &j in self.eh[l].list.iter() {
                        let j = j as usize;
                        let lon = self.veh[j].s > self.veh[m].s - self.veh[m].vlen && self.veh[j].s - self.veh[j].vlen < self.veh[m].s;
                        let lat = (self.lanes[l].off + self.veh[j].lat - (self.corr_mid(c) + self.veh[m].lat)).abs() < half_w(self.veh[j].kind) + half_w(KIND_MOTO) - 0.05;
                        if lon && lat {
                            out.push((m as u32, j as u32));
                        }
                    }
                }
            }
        }
        out
    }

    /// Diagnóstico (testes): motos no corredor agora e listas de cada corredor ocupado.
    pub fn corridor_lists(&self) -> Vec<Vec<u32>> {
        let mut act = Vec::new();
        self.corr_active(&mut act);
        act.iter().map(|&c| self.corr_veh[c as usize].clone()).collect()
    }

    pub fn in_corridor(&self, i: usize) -> bool {
        i < self.vex.len() && self.alive[i] && self.vex[i].corr != NONE
    }

    /// Diagnóstico (testes): motos do corredor paradas na linha à frente do primeiro carro (parado) da faixa de referência.
    pub fn corridor_ahead_at_line(&self) -> usize {
        let mut act = Vec::new();
        self.corr_active(&mut act);
        act.iter()
            .filter_map(|&c| self.corr_veh[c as usize].last().map(|&m| m as usize))
            .filter(|&m| {
                let e = self.veh[m].edge as usize;
                self.eh[e].len - self.veh[m].s < 1.0
                    && self.eh[e].list.last().is_some_and(|&j| self.veh[j as usize].v < 0.1 && self.veh[j as usize].s < self.veh[m].s)
            })
            .count()
    }

    pub fn dbg_veh(&self, i: usize) -> String {
        format!("#{i}k{} e{} lat{:.2} off{:.2} s{:.1}/{:.0} v{:.1} c{} ch{} ok{} w{:.0}", self.veh[i].kind, self.veh[i].edge, self.veh[i].lat, self.lanes.get(self.veh[i].edge as usize).map_or(f32::NAN, |l| l.off), self.veh[i].s, self.eh[self.veh[i].edge as usize].len, self.veh[i].v, self.vex[i].corr as i64, self.veh[i].choice as i64, self.veh[i].enter_ok as u8, self.veh[i].wait)
    }

    pub fn debug_slots(&self) -> usize {
        self.alive.len()
    }

    /// Diagnóstico (testes): tempo parado (s) de cada moto na rede.
    /// Diagnóstico para testes: espera (s) de cada moto no corredor agora.
    pub fn corridor_waits(&self) -> Vec<f32> {
        self.corr_veh.iter().flatten().map(|&i| self.veh[i as usize].wait).collect()
    }

    /// Diagnóstico para testes: motos paradas há entre `a` e `b` s.
    pub fn moto_ids_waiting(&self, a: f32, b: f32) -> Vec<usize> {
        (0..self.alive.len()).filter(|&i| self.alive[i] && self.veh[i].kind == KIND_MOTO && self.veh[i].wait > a && self.veh[i].wait <= b).collect()
    }

    pub fn moto_waits(&self) -> Vec<f32> {
        (0..self.alive.len()).filter(|&i| self.alive[i] && self.veh[i].kind == KIND_MOTO).map(|i| self.veh[i].wait).collect()
    }

    /// Motos no corredor agora.
    pub fn motos_in_corridor(&self) -> usize {
        let mut act = Vec::new();
        self.corr_active(&mut act);
        act.iter().map(|&c| self.corr_veh[c as usize].len()).sum()
    }
}
