//! Simulação microscópica de tráfego (carros e ônibus) sobre a rede.
//!
//! Elementos de via ("arestas"): primeiro todas as faixas, depois cada conversão ligada (a trajetória
//! dentro do cruzamento). Cada veículo está em exatamente uma aresta, ordenado por posição da frente
//! (`s`). Longitudinal: IDM. Lateral: troca de faixa obrigatória (rota) e discricionária (simplificada).
//! Cruzamentos: semáforo (verde/amarelo/vermelho, esquerda permissiva) e preferência (via principal,
//! rotatória, direita) por aceitação de brecha, mais *keep-clear*. Tudo determinístico por semente.

pub mod bus;
pub mod contra;
pub mod corridor;
mod hot;
pub mod metrics;
pub mod route;

use crate::demand;
use crate::geo::*;
use crate::net::*;
use hot::*;
use route::*;
use serde::Deserialize;

thread_local! {
    pub static REASON: std::cell::Cell<u32> = std::cell::Cell::new(0);
    /// veículo responsável pelo último bloqueio em `may_enter` (-1 = nenhum)
    pub static BLOCKER: std::cell::Cell<i64> = std::cell::Cell::new(-1);
}
pub const SINK: u32 = u32::MAX - 1;
const LOOKAHEAD: f32 = 150.0;
/// rotas em tempo real: um lote de árvores pedido no passo k é instalado exatamente no passo k + `ROUTE_LAG`
/// (3 s), calculado aqui ou em outro worker; o resultado não depende de quem calculou nem da velocidade da máquina
const ROUTE_LAG: u64 = 15;
/// ritmo do recálculo em nós de Dijkstra por passo (o mesmo de quando a árvore era feita em fatias no passo):
/// nz·faixas/900 (volta em ~3 min), entre estes limites; vira tantas árvores por lote ou um lote a cada tantos passos
const ROUTE_BUDGET_MIN: usize = 2_000;
const ROUTE_BUDGET_MAX: usize = 6_000;
const ROUTE_BATCH_MAX: usize = 8;
const MIN_GAP: f32 = 0.3;
/// tamanho do bloco da leitura antecipada (`touch_edges`)
const TOUCH: usize = 32;

#[derive(Deserialize, Clone, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct SimParams {
    pub seed: u64,
    /// hora do dia de início (h)
    pub hour: f64,
    pub bus_share: f64,
    pub beta: f64,
    pub intrazone: bool,
    /// % de motoristas que ignoram a proibição de conversão quando estão na faixa errada
    pub illegal_pct: f64,
    pub od_manual: std::collections::HashMap<String, f64>,
    /// Matriz fixada por hora do dia (24 entradas, veíc./h por "idOrigem>idDestino"). Quando presente,
    /// substitui `od_manual` e acompanha o relógio da simulação (importação da Pesquisa OD).
    pub od_hourly: Vec<std::collections::HashMap<String, f64>>,
    /// recalcula as rotas com o tempo medido nos trechos durante a simulação (estilo Waze)
    pub reroute: bool,
    /// % de motoristas que seguem o tempo real (app); os demais usam o tempo de fluxo livre
    pub app_pct: f64,
    /// erro de percepção (fração do tempo da próxima faixa) que espalha motoristas entre caminhos parecidos
    pub perception: f64,
    /// % de motoristas que entram no cruzamento sem espaço garantido na saída e podem ficar parados dentro dele
    /// ("fechar o cruzamento", proibido pelo CTB art. 45); os demais só entram com espaço para sair
    pub box_block_pct: f64,
    /// com linhas de ônibus carregadas: os ônibus seguem as linhas (e `bus_share` não vale); desligado, volta ao sorteio
    pub bus_lines: bool,
    /// tempo de parada no ponto (s): mínimo (portas, seta) e máximo; entre eles, 2,5 s por passageiro embarcando
    pub bus_dwell_min: f64,
    pub bus_dwell_max: f64,
    /// passageiros embarcando por parada na hora de pico (média; a hora segue o perfil da OD)
    pub bus_pax_peak: f64,
    /// variação (± s) do horário de partida de cada viagem
    pub bus_jitter: f64,
    /// % de motoristas que usam a faixa exclusiva de ônibus
    pub bus_lane_car_pct: f64,
    /// % de motoristas que param no ponto de ônibus (uma vez por viagem, no primeiro ponto da faixa)
    pub bus_stop_car_pct: f64,
    /// % do fluxo gerado (modelo gravitacional ou `od_hourly`) que nasce como moto; não vale com `od_hourly_moto`
    pub moto_share: f64,
    /// Matriz de motos fixada por hora do dia (24 entradas, veíc./h por "idOrigem>idDestino"), somada aos carros
    /// (importação da Pesquisa OD: motocicleta + mototáxi). Vazia = sem matriz de motos.
    pub od_hourly_moto: Vec<std::collections::HashMap<String, f64>>,
    /// motos andam no corredor entre duas faixas do mesmo sentido quando o trânsito está lento (fase 8)
    pub moto_corridor: bool,
    /// % dos motociclistas que avançam o vermelho com o cruzamento livre (parados na linha, com brecha folgada)
    pub moto_red_pct: f64,
    /// % dos motociclistas que usam a faixa exclusiva de ônibus
    pub moto_bus_lane_pct: f64,
    /// % dos motociclistas que andam na contramão em trechos curtos de mão única para cortar caminho
    pub moto_contra_pct: f64,
    /// % dos motociclistas que usam o corredor também com o trânsito andando (limites acima dos da fase 8)
    pub moto_corr_fast_pct: f64,
}
impl Default for SimParams {
    fn default() -> Self {
        SimParams { seed: 1, hour: 8.0, bus_share: 2.0, beta: 0.08, intrazone: false, illegal_pct: 0.0, od_manual: Default::default(), od_hourly: Vec::new(), reroute: true, app_pct: 60.0, perception: 0.3, box_block_pct: 0.0, bus_lines: true, bus_dwell_min: 8.0, bus_dwell_max: 90.0, bus_pax_peak: 6.0, bus_jitter: 60.0, bus_lane_car_pct: 0.0, bus_stop_car_pct: 0.0, moto_share: 0.0, od_hourly_moto: Vec::new(), moto_corridor: true, moto_red_pct: 0.0, moto_bus_lane_pct: 0.0, moto_contra_pct: 0.0, moto_corr_fast_pct: 0.0 }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SimInit {
    pub zones: Vec<demand::ZoneIn>,
    pub params: SimParams,
    /// placas de preferência escolhidas pelo usuário (`nóOsm|approach_key` -> 1 preferencial, 2 dê a preferência, 3 pare)
    #[serde(skip)]
    pub prios: std::collections::HashMap<String, u8>,
    /// linhas de ônibus encaixadas na rede (vazio = sem linhas)
    #[serde(skip)]
    pub bus: Vec<bus::BusRoute>,
}

/// Hierarquia padrão de uma aproximação (menor = mais preferencial): rotatória, depois classe da via.
pub fn approach_rank(net: &Net, end: u32) -> i16 {
    let s = &net.segs[(end >> 1) as usize];
    if s.roundabout { 0 } else { s.hw as i16 + 1 }
}

/// O que a escolha de rota precisa saber do motorista.
#[derive(Clone, Copy)]
struct Drv {
    tgt: usize,
    /// segue o tempo real (árvores recalculadas) ou o de fluxo livre
    app: bool,
    seed: u32,
    /// pode usar faixa exclusiva de ônibus (ônibus, ou carro da parcela `bus_lane_car_pct`)
    bus_ok: bool,
    /// moto da parcela que anda na contramão (pode escolher as conversões `moto_only`)
    contra: bool,
    /// ônibus de linha: plano (`NONE` = carro ou ônibus sem linha), passo atual e passo/faixa da próxima parada
    route: u32,
    step: u32,
    stop_step: u32,
    stop_lane: u32,
}

/// Matriz horária (`od_hourly`/`od_hourly_moto`, 24 entradas "idOrigem>idDestino" → veículos/h) já ligada aos
/// índices das zonas, para interpolar sem `String` nem `HashMap` a cada recálculo (com 253 zonas eram milhares de
/// chaves clonadas e 64 mil `format!` num único passo). Mesma interpolação linear entre horas inteiras do perfil das
/// zonas (`demand::profile_at`); uma célula vale na hora se aparece em alguma das duas horas vizinhas.
#[derive(Default)]
struct OdTable {
    /// (origem, destino, valor por hora, horas em que a chave aparece: bit k = hora k)
    cells: Vec<(u32, u32, [f64; 24], u32)>,
}

impl OdTable {
    /// `canonical`: só chaves escritas exatamente como `"{id}>{id}"` (o que `demand::forced_cells` procura);
    /// senão aceita espaços em volta dos números (como lia a matriz de motos).
    fn build(h: &[std::collections::HashMap<String, f64>], idx: &std::collections::HashMap<i64, usize>, canonical: bool) -> OdTable {
        let mut at: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        let mut cells: Vec<(u32, u32, [f64; 24], u32)> = Vec::new();
        for (hr, m) in h.iter().enumerate().take(24) {
            for (k, &v) in m {
                let pos = match at.get(k.as_str()) {
                    Some(&p) => p,
                    None => {
                        let Some((a, b)) = k.split_once('>') else { continue };
                        let (a, b) = if canonical { (a, b) } else { (a.trim(), b.trim()) };
                        let (Ok(a), Ok(b)) = (a.parse::<i64>(), b.parse::<i64>()) else { continue };
                        if canonical && *k != format!("{a}>{b}") {
                            continue;
                        }
                        let (Some(&i), Some(&j)) = (idx.get(&a), idx.get(&b)) else { continue };
                        cells.push((i as u32, j as u32, [0.0; 24], 0));
                        at.insert(k.as_str(), cells.len() - 1);
                        cells.len() - 1
                    }
                };
                cells[pos].2[hr] = v;
                cells[pos].3 |= 1 << hr;
            }
        }
        OdTable { cells }
    }

    /// Células na hora `hour`: (origem, destino, veículos/h).
    fn at(&self, hour: f64) -> impl Iterator<Item = (usize, usize, f64)> + '_ {
        let hr = hour.rem_euclid(24.0);
        let (i, f) = (hr.floor() as usize % 24, hr - hr.floor());
        let k = (i + 1) % 24;
        self.cells.iter().filter(move |c| c.3 & (1 << i | 1 << k) != 0).map(move |c| {
            let a = if c.3 & (1 << i) != 0 { c.2[i] * (1.0 - f) } else { 0.0 };
            let b = if c.3 & (1 << k) != 0 { c.2[k] * f } else { 0.0 };
            (c.0 as usize, c.1 as usize, a + b)
        })
    }
}

/// Partes da demanda que não mudam durante a simulação, montadas no primeiro recálculo da matriz.
#[derive(Default)]
struct DemandCache {
    zones: Vec<demand::ZoneIn>,
    statics: Vec<demand::ZoneOut>,
    /// tempos entre zonas (min); só guardado quando vem da cópia de fluxo livre (não muda mais)
    t: Option<Vec<Vec<f64>>>,
    /// `od_manual` por índice (sem `od_hourly`)
    manual: Vec<Vec<Option<f64>>>,
    car: Option<OdTable>,
    moto: Option<OdTable>,
}

/// Ruído determinístico em [-1, 1] por (motorista, faixa): a mesma faixa sempre "parece" igual ao mesmo motorista.
fn noise(seed: u32, x: u32) -> f32 {
    let mut z = ((seed as u64) << 32 | x as u64).wrapping_add(0x9E3779B97F4A7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}

/// Tempo em meio segundo (u16) para a cópia de fluxo livre das árvores.
fn enc_t(d: f32) -> u16 {
    if d.is_finite() { (d * 2.0).round().min(65534.0) as u16 } else { u16::MAX }
}
fn dec_t(v: u16) -> f32 {
    if v == u16::MAX { f32::INFINITY } else { v as f32 * 0.5 }
}

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1B54A32D192ED03)
    }
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn f(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.f()
    }
    fn exp(&mut self, rate: f64) -> f64 {
        -((1.0 - self.f() as f64).max(1e-12)).ln() / rate
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Ponto de destino: um nó dentro da zona `zone`. `local[i]` é o tempo (s) da i-ésima faixa interna da zona até ele
/// (infinito se não chega por dentro da zona); `mean` é a média dos finitos (estimativa do trecho interno).
struct Target {
    node: u32,
    zone: u16,
    local: Vec<f32>,
    mean: f32,
    /// fração das faixas internas que chegam ao ponto
    reach: f32,
}

/// Teto de floats nas árvores locais; passado dele, só se reaproveitam pontos já criados na zona.
const LOCAL_BUDGET: usize = 16_000_000;

struct LaneRt {
    seg: u32,
    dir: u8,
    idx: u8,
    len: f32,
    /// deslocamento lateral do centro da faixa
    off: f32,
    /// arco (m) no eixo do trecho em que a faixa começa (dir 0) ou termina (dir 1)
    a0: f32,
    to_node: u32,
    end_id: u32,
    bus: bool,
    vfree: f32,
    rank: i16,
    /// placa "Pare": exige parada total antes de entrar
    stop: bool,
    ring: bool,
    dirseg: u32,
    /// arestas de saída (conversões ligadas)
    conns: Vec<u32>,
    /// faixa de contramão só de motos (fase 9, `contra.rs`)
    contra: bool,
}

struct ConnRt {
    node: u32,
    from: u32,
    to: u32,
    kind: u8,
    len: f32,
    curve: [f32; 8],
    pen: f32,
    /// parte da penalidade que é espera no cruzamento (substituída pela medição quando há dados)
    jpen: f32,
    vturn: f32,
    rank: i16,
    ring: bool,
    /// direção de saída do nó pela ponta de chegada (para a regra da direita)
    u_me: V2,
    /// conversão só de ônibus (`CONN_BUS`)
    bus_only: bool,
    /// entrada numa faixa de contramão: só para a moto da parcela `MB_CONTRA` (fora do roteador)
    moto_only: bool,
}

/// `x.rem_euclid(c)` para `c > 0`, bit a bit igual, sem a chamada de `fmod` (feita em software no nativo e no WASM,
/// ~1,7 % do passo com os ~1.000 semáforos do Recife). Com `c` inteiro e `x ≥ 2c`: `n·c` é exato (inteiro < 2^53),
/// `x − n·c` também (Sterbenz: `n·c` fica entre `x/2` e `2x`), e o resto verdadeiro é representável, então a correção
/// de ±`c` quando `n` sai um a mais ou a menos também é exata. Fora disso, `rem_euclid`.
#[inline]
pub(crate) fn rem_pos(x: f64, c: f64) -> f64 {
    if c.fract() == 0.0 && x >= 2.0 * c && x < 4.0e15 {
        let n = (x / c).floor();
        let r = x - n * c;
        if r < 0.0 {
            return r + c;
        }
        if r >= c {
            return r - c;
        }
        return r;
    }
    x.rem_euclid(c)
}

/// Resultado guardado de `stay_cost` para um veículo e uma faixa. Vale enquanto a chave bate: faixa, ponto de destino,
/// versão da árvore da zona de destino (`zver`) e as flags do motorista que entram no cálculo (app, ônibus, contramão).
/// O resto (`sc`, penalidades, árvores locais, ruído da percepção) não muda durante a viagem; ao nascer, o slot é zerado.
#[derive(Clone, Copy)]
struct ScMemo {
    l: u32,
    tgt: u32,
    ver: u32,
    fl: u8,
    cost: f32,
    conn: u32,
}

const SC_MEMO_EMPTY: ScMemo = ScMemo { l: NONE, tgt: 0, ver: 0, fl: 0, cost: 0.0, conn: NONE };
/// entradas por veículo, indexadas por `faixa & 3` (as faixas de um trecho são consecutivas)
const SC_MEMO_N: usize = 4;

/// Dados de uma conversão de saída que `stay_cost` lê, contíguos por faixa de origem (`sc_off`): evita carregar a
/// `ConnRt` inteira e a faixa de destino a cada consulta (falhas de cache dominavam o custo).
#[derive(Clone, Copy)]
struct ScConn {
    /// id da conversão (aresta)
    c: u32,
    /// faixa de destino
    to: u32,
    /// `pen + contra_pen`
    pen: f32,
    /// `pen + tempo livre da faixa de destino` (escala do erro de percepção)
    err_base: f32,
    dirseg: u32,
    lane_local: u32,
    zone: u16,
    /// SC_BUS_ONLY | SC_MOTO_ONLY | SC_TO_BUS
    flags: u8,
}
const SC_BUS_ONLY: u8 = 1;
const SC_MOTO_ONLY: u8 = 2;
const SC_TO_BUS: u8 = 4;

/// Conversão que chega a uma faixa (lista achatada `lin`), com o que a fila justa e a fusão leem dela.
#[derive(Clone, Copy)]
struct LinE {
    c: u32,
    node: u32,
    from: u32,
    /// ponta (`end_id`) da faixa de origem, para o estado do semáforo
    from_end: u32,
    rank: i16,
}

#[derive(Clone, Copy)]
struct Conflict {
    other: u32,
    s_me: f32,
    s_other: f32,
    merge: bool,
    /// meia extensão (m, ao longo das duas trajetórias) da área que um veículo ocupa ao passar pelo ponto
    w: f32,
    /// faixas de destino e de origem da outra conversão e ponta (`end_id`) da de origem
    to: u32,
    from: u32,
    from_end: u32,
    /// a faixa de origem da outra é mais curta que `SHORT_APPROACH`
    short: bool,
    /// a outra tem preferência sobre esta (`has_priority`), sem e com semáforo; mesma hierarquia
    prio: bool,
    prio_sig: bool,
    same_rank: bool,
}

struct SigRt {
    offset: f64,
    cycle: f64,
    phases: Vec<(f64, f64, f64, Vec<u32>)>,
}

#[derive(Default, Clone, Debug)]
pub struct Stats {
    pub spawned: u64,
    pub finished: u64,
    pub lost: u64,
    pub queued: u64,
    pub travel_sum: f64,
    pub red_runs: u64,
    pub lane_changes: u64,
    pub illegal_moves: u64,
    /// freadas bruscas (desaceleração > 5 m/s²), contadas uma vez por episódio
    pub harsh_brakes: u64,
    /// trocas de faixa na linha contínua antes do nó (quem ficou preso na fila da faixa errada)
    pub solid_crossings: u64,
    /// viagens da matriz que não nasceram: nenhuma faixa de origem da zona tem caminho até o destino
    pub skipped: u64,
    /// pares de veículos com as carrocerias sobrepostas dentro de um cruzamento, em conversões cujas trajetórias se
    /// cruzam (um por episódio): falha de comportamento, deve ser 0
    pub junction_overlaps: u64,
    /// idem, entre conversões que não se cruzam mas passam perto demais (geometria das curvas)
    pub junction_overlaps_geom: u64,
    /// veículos que ficaram parados (> 2 s) dentro de um cruzamento (um por episódio)
    pub box_stops: u64,
    /// entradas no cruzamento sem espaço para sair do outro lado (CTB art. 45), das quais por quem "fecha o cruzamento"
    pub box_entries: u64,
    pub box_entries_blockers: u64,
    /// veículos-segundo parados à espera de um ponto de conflito ocupado por quem está dentro do cruzamento
    pub box_wait_s: f64,
    /// impasses dentro do cruzamento desfeitos ignorando a ocupação (após `OCC_DEADLOCK` s parado)
    pub occ_deadlocks: u64,
    /// ônibus de linha: nascidos, concluídos, paradas atendidas e perdidas, tempo embarcando (s)
    pub bus_spawned: u64,
    pub bus_finished: u64,
    pub bus_stops: u64,
    pub bus_stops_missed: u64,
    pub bus_dwell_s: f64,
    /// carros da parcela que pararam no ponto de ônibus
    pub cars_at_bus_stop: u64,
    /// motos nascidas e concluídas (também contadas em `spawned`/`finished`)
    pub moto_spawned: u64,
    pub moto_finished: u64,
    /// entradas de motos no corredor e moto-segundos andando nele
    pub corridor_entries: u64,
    pub corridor_s: f64,
    /// soma dos tempos de viagem das motos concluídas (s)
    pub moto_travel_sum: f64,
    /// motos da parcela que avançaram o vermelho com o cruzamento livre (não contam em `red_runs`)
    pub moto_red_go: u64,
    /// entradas de motos na contramão e moto-segundos andando nela
    pub contra_entries: u64,
    pub contra_s: f64,
}

/// floats por veículo no quadro enviado à interface (ver `Sim::snapshot`)
pub const SNAP_STRIDE: usize = 7;

/// Tipo de veículo (`Sim::kind`, 7ª posição do snapshot).
pub const KIND_CAR: u8 = 0;
pub const KIND_BUS: u8 = 1;
pub const KIND_MOTO: u8 = 2;
/// comportamentos por parcela dos motociclistas (fase 9), bits de `moto_beh`
pub const MB_RED: u8 = 1;
pub const MB_BUS: u8 = 2;
pub const MB_CONTRA: u8 = 4;
pub const MB_FAST: u8 = 8;
/// estado: a moto da parcela `MB_RED` decidiu avançar o vermelho nesta faixa (limpo ao entrar na conversão)
const MB_REDGO: u8 = 16;
/// parada na linha há tanto tempo (s) antes de avançar o vermelho, e brecha exigida (s) a quem tem o verde
const MOTO_RED_WAIT: f32 = 2.0;
const MOTO_RED_GAP: f32 = 4.0;

fn lc_block_text(c: u8) -> &'static str {
    match c {
        1 => "faixa incompatível",
        2 => "linha contínua perto do nó",
        3 => "seta ligada, aguardando",
        4 => "sem vão à frente na faixa vizinha",
        5 => "sem vão atrás na faixa vizinha",
        6 => "moto no corredor",
        _ => "nenhuma",
    }
}

/// zíper: folga (s) entre chegadas ao ponto de convergência e espera (s) a partir da qual a outra corrente cede
const MERGE_GAP: f32 = 1.0;
const MERGE_WAIT: f32 = 2.0;
/// abaixo desta velocidade (m/s) a corrente está em fila e alterna um a um; acima, só cede após `MERGE_COURTESY` s de espera
const MERGE_SLOW: f32 = 5.0;
const MERGE_COURTESY: f32 = 20.0;
/// Fusão cedendo à via preferencial: freada (m/s²) que o IDM do seguidor da preferencial pode pedir quando quem entra
/// fica à frente dele (critério de segurança do MOBIL, `b_safe`).
const MERGE_BRAKE: f32 = 2.0;

/// MOBIL: polidez (peso do incômodo aos outros), limiar (m/s²), viés de manter a direita, freada máxima imposta ao novo seguidor
const MOBIL_P: f32 = 0.3;
const MOBIL_TH: f32 = 0.2;
const MOBIL_BIAS: f32 = 0.3;
const MOBIL_SAFE: f32 = 4.0;
/// fração de motoristas que cedem passagem a quem está com seta para uma troca obrigatória
const COURTESY: f32 = 0.7;

/// quanto a ocupação da faixa de destino encarece a troca de faixa (faixa cheia = custo × (1 + k))
const LC_OCC_K: f32 = 4.0;

/// desaceleração (m/s²) a partir da qual a freada conta como brusca
const HARSH: f32 = 5.0;

/// meia largura de um veículo mais folga (m): base da área ocupada num ponto de conflito
const OCC_HALF_W: f32 = 1.2;
/// curvas que não se cruzam mas passam a menos disto (m, entre os eixos) contam como conflito
const NEAR_CONFLICT: f64 = 1.8;
/// dentro do cruzamento, depois de tanto tempo parado o veículo deixa de respeitar a ocupação (sai do impasse)
const OCC_DEADLOCK: f32 = 40.0;
/// Freada que o motorista aceita para parar no amarelo (MBST vol. V, CONTRAN 2022: 3 m/s²).
const AMBER_DECEL: f32 = 3.0;
/// Quem seguiu no amarelo mantém a decisão até este tempo de vermelho (dentro do vermelho geral de 2 s).
const AMBER_COMMIT: f32 = 1.5;
/// Faixa concorrente mais curta que isto: a brecha também olha quem vem antes dela (`fast_before`).
const SHORT_APPROACH: f32 = 30.0;
/// Só quem vem rápido antes da faixa concorrente curta conta (os lentos ainda estão à vista dela a tempo).
const FAST_BEFORE: f32 = 9.0;

/// metros finais da faixa, antes do nó, em que não se troca de faixa (linha contínua)
const LC_SOLID_ZONE: f32 = 12.0;
/// tempo mínimo de seta ligada antes de mudar de faixa (s)
const LC_BLINK: f32 = 1.0;

/// Corredor de motos (fase 8): faixa virtual entre duas faixas vizinhas do mesmo sentido. A moto entra quando o fluxo
/// ao lado anda abaixo de `CORR_VMAX` (m/s, 20 km/h), sai acima de `CORR_VOUT` e anda até `CORR_DV` acima dele.
const CORR_VMAX: f32 = 5.6;
const CORR_VOUT: f32 = 11.0;
const CORR_DV: f32 = 4.2;
/// limites da parcela "corredor rápido" (fase 9): entra abaixo de 40 km/h, sai acima de 60 km/h, até +25 km/h
const CORR_VMAX_FAST: f32 = 11.1;
const CORR_VOUT_FAST: f32 = 16.7;
const CORR_DV_FAST: f32 = 6.9;
/// distância mínima (m) entre os centros de duas faixas para haver corredor
const CORR_MIN_W: f32 = 2.8;
/// até onde (m) se olha à frente o fluxo das faixas ao lado e quem invade o corredor
const CORR_LOOK: f32 = 40.0;
/// nó sem semáforo: o corredor acaba a esta distância (m) da linha e a moto volta para uma faixa antes dele
const CORR_END_FREE: f32 = 6.0;
/// custo (s) de cada moto já na fila do corredor, na escolha entre os dois corredores de uma faixa
const CORR_QUEUE_S: f32 = 1.5;
/// tempo (s) que a carroceria de quem troca de faixa leva para atravessar o corredor (`lat` volta a 1,8 m/s)
const CORR_SLIDE: f32 = 2.0;
/// as motos paradas na linha saem na frente do primeiro carro (parado) só nestes primeiros segundos do verde
const CORR_GREEN_HEAD: f32 = 3.0;
/// depois disso, a moto só entra na conversão na frente de carro que freie no máximo isto (m/s²) por ela
const CORR_CUT_BRAKE: f32 = 1.5;
/// meia largura (m) da carroceria por tipo, para quem invade o corredor
fn half_w(kind: u8) -> f32 {
    match kind {
        KIND_BUS => 1.25,
        KIND_MOTO => 0.45,
        _ => 0.9,
    }
}

struct RouteBatch {
    zones: Vec<u32>,
    trees: Vec<Option<Vec<f32>>>,
    /// passo em que o lote é instalado
    due: u64,
}

pub struct Sim {
    pub time: f64,
    pub dt: f32,
    pub stats: Stats,
    nl: usize,
    lanes: Vec<LaneRt>,
    conns: Vec<ConnRt>,
    /// arestas: lista de veículos e campos quentes (ver `hot.rs`)
    eh: Vec<EdgeHot>,
    /// 1 bit por aresta: ligada se a lista dela não está vazia (o passo só percorre as ocupadas, em ordem)
    occ_bits: Vec<u64>,
    /// arestas ocupadas no passo atual (buffer reaproveitado)
    active: Vec<u32>,
    node_conns: Vec<Vec<u32>>,
    /// conversões que chegam a cada faixa
    lane_in: Vec<Vec<u32>>,
    /// conflitos de cada conversão, calculados na primeira consulta: `conf_flat[eh[c].a..][..eh[c].n]`. Arena contígua:
    /// sem `Rc` (o contador de referências custava uma falha de cache por consulta)
    conf_flat: Vec<Conflict>,
    /// tempo até a zona de destino por faixa (até o primeiro nó dela): vale enquanto o veículo está fora da zona
    zone_dist: Vec<Vec<f32>>,
    /// cópia de fluxo livre de `zone_dist` (meio segundo), para quem não usa app e para o tempo livre da viagem
    zone_free: Vec<Vec<u16>>,
    /// faixas-alvo de cada zona (as que terminam num nó dela) e árvore em recálculo
    zone_tl: Vec<Vec<u32>>,
    /// lote de árvores pedido e ainda não instalado
    route_batch: Option<RouteBatch>,
    /// árvores calculadas fora da simulação (outro worker): o lote pedido espera a ponte buscar (`route_take`);
    /// sem isso (ou se a resposta não chegar a tempo), são calculadas aqui no passo de instalação
    route_ext: bool,
    route_out: bool,
    /// instante em que a árvore de cada zona foi recalculada pela última vez
    tree_at: Vec<f64>,
    /// veículos em circulação rumo a cada zona (prioridade do recálculo)
    to_zone: Vec<u32>,
    pub reroutes: u64,
    /// atraso medido por conversão (s, média móvel de quem passou), instante da última amostra e penalidade viva
    conn_delay: Vec<f32>,
    conn_seen: Vec<f32>,
    live_pen: Vec<f32>,
    /// pontos de destino sorteados (nó dentro de uma zona + roteamento local até ele), criados quando alguém os sorteia
    targets: Vec<Target>,
    target_of: std::collections::HashMap<(u16, u32), u32>,
    zone_targets: Vec<Vec<u32>>,
    /// nós candidatos a destino de cada zona
    zone_cand: Vec<Vec<u32>>,
    /// faixas internas de cada zona (as duas pontas dentro) e, por faixa, a zona e o índice nela
    zone_lanes: Vec<Vec<u32>>,
    /// nó de chegada de cada faixa de `zone_lanes` (`NONE` nas de ônibus), para `make_target`
    zone_ends: Vec<Vec<u32>>,
    lane_zone: Vec<u16>,
    lane_local: Vec<u32>,
    /// conversões de saída de cada faixa em formato compacto para `stay_cost` (faixa l: `sc[sc_off[l]..sc_off[l + 1]]`)
    sc: Vec<ScConn>,
    /// contadores de diagnóstico (`perf_sim`): pontos de destino criados, conversões com conflitos montados
    pub lazy_built: [u64; 2],
    /// `stay_cost` já calculado por veículo (`stay_cost_of`)
    sc_memo: Vec<[std::cell::Cell<ScMemo>; SC_MEMO_N]>,
    /// versão da árvore de cada zona (`zone_dist`/`zone_free`): sobe a cada troca, invalida `sc_memo`
    zver: Vec<u32>,
    sc_off: Vec<u32>,
    /// `lane_in` achatado (faixa l: `lin[lin_off[l]..lin_off[l + 1]]`)
    lin: Vec<LinE>,
    lin_off: Vec<u32>,
    /// (penalidade sem a espera do cruzamento, espera típica) de cada conversão, para `refresh_live_pen`
    conn_pens: Vec<(f32, f32)>,
    /// faixas ocupadas no último `refresh_live_pen` (multiplicador de troca diferente de 1) e área de trabalho
    lc_prev: Vec<u32>,
    lc_occ: Vec<u32>,
    /// conversões com `conn_seen` finito (a ordem não importa: cada uma só escreve a sua penalidade)
    seen_conns: Vec<u32>,
    lrouter: LaneRouter,
    local_used: usize,
    /// custo de trocar de faixa em cada faixa (s)
    lane_w: Vec<f32>,
    /// pares sobrepostos na última verificação (episódios de `Stats::junction_overlaps`)
    overlap_prev: std::collections::HashSet<(u32, u32)>,
    /// instante em que o veículo chegaria ao fim da faixa atual em fluxo livre (base do atraso por conversão)
    t_due: Vec<f32>,
    /// instante em que a viagem foi pedida (entra na fila de entrada)
    t_req: Vec<f32>,
    /// por zona de origem: (espera na fila de entrada, tempo na faixa de nascimento, veículos) — diagnóstico das divisas
    pub entry_stats: Vec<(f64, f64, u32)>,
    zone_ids: Vec<i64>,
    zone_poly: Vec<Vec<[f64; 2]>>,
    zone_gateway: Vec<bool>,
    zone_profile: Vec<Vec<f64>>,
    zone_gen: Vec<f64>,
    zone_attr: Vec<f64>,
    sink: Vec<Vec<bool>>,
    gates: Vec<Vec<u32>>,
    /// comprimento acumulado das faixas de origem de cada zona (sorteio proporcional à extensão de rua)
    gate_cum: Vec<Vec<f32>>,
    params: SimParams,
    /// taxa de viagens (veículos/s) por par origem->destino na hora corrente
    rate: Vec<Vec<f64>>,
    next_spawn: Vec<Vec<f64>>,
    pending: Vec<std::collections::VecDeque<(u32, u16, u8, f32)>>,
    /// faixas com fila de entrada não vazia (para não varrer todas as faixas a cada passo)
    pend_gates: Vec<u32>,
    /// menor `next_spawn[i][j]` de cada zona de origem (linha sem nascimento devido é pulada)
    row_next: Vec<f64>,
    rng: Rng,
    /// matriz de motos (`od_hourly_moto`): taxas, próximo nascimento e menor por origem, com PRNG próprio para que,
    /// sem a matriz, a simulação seja exatamente a de antes
    rate_m: Vec<Vec<f64>>,
    next_spawn_m: Vec<Vec<f64>>,
    row_next_m: Vec<f64>,
    rng_moto: Rng,
    next_matrix_at: f64,
    /// recálculos da matriz OD feitos (diagnóstico de passos longos)
    pub matrix_refreshes: u32,
    dem: Option<DemandCache>,
    sigs: Vec<SigRt>,
    end_state: Vec<u8>,
    red_age: Vec<f32>,
    /// tempo (s) desde que a ponta abriu (verde), para a saída das motos na frente (`corr_pick`)
    green_age: Vec<f32>,
    /// pontas controladas por algum semáforo (as demais ficam sempre em 0)
    sig_ends: Vec<u32>,
    // veículos: campos de todo passo e os demais (ver `hot.rs`); os raros ficam em vetores próprios
    alive: Vec<bool>,
    free: Vec<u32>,
    veh: Vec<VehHot>,
    vex: Vec<VehExt>,
    t_spawn: Vec<f32>,
    /// pedidos de passagem do passo: (faixa de destino, veículo com seta), ordenados
    wants: Vec<(u32, u32)>,
    /// faixa com algum pedido de passagem em `wants`
    want_lane: Vec<bool>,
    /// buffers reaproveitados entre passos
    movers: Vec<(u32, u32)>,
    /// quem passou do fim da aresta na integração (candidatos a `movers`)
    at_end: Vec<u32>,
    inside: Vec<(u32, u32)>,
    overlap_now: std::collections::HashSet<(u32, u32)>,
    /// a última chamada de `occ_obstacle` deixou de respeitar alguma ocupação por impasse
    occ_skipped: bool,
    tick: u64,
    multi: Vec<u32>,
    pub n_alive: usize,
    pub metrics: metrics::Metrics,
    t_free: Vec<f32>,
    start_time: f64,
    /// tempo acumulado (ms) por fase do passo — só nativo, para os testes de desempenho
    pub prof: [f64; 7],
    pub red_log: Vec<(u32, f32, u32, f32, f32)>,
    /// diagnóstico (testes): descrição de cada sobreposição nova, se ligado
    pub overlap_log: Option<Vec<String>>,
    /// diagnóstico (só com `overlap_log`): últimos estados (aresta, s, v, pode entrar, sinal no fim da faixa: 9 = na conversão) de cada veículo
    hist: Vec<std::collections::VecDeque<(u32, f32, f32, bool, u8)>>,
    /// conversões que entram no roteador dos carros (as só de ônibus vêm depois delas)
    n_car_conns: usize,
    // ônibus de linha (ver `bus.rs`)
    bus_plans: Vec<bus::BusPlan>,
    bus_lines: Vec<bus::BusLineStats>,
    /// (instante, plano, intervalo programado) de cada partida, em ordem; a próxima a sair; fila de quem não coube
    bus_deps: Vec<(f64, u32, f32)>,
    bus_next: usize,
    bus_queue: std::collections::VecDeque<(u32, f32, f32)>,
    bus_hour: [f64; 24],
    /// última passagem (instante) por parada de cada plano
    stop_last: Vec<Vec<f32>>,
    /// pontos de ônibus de cada faixa (posição na faixa), para os carros da parcela que param no ponto
    lane_stops: std::collections::HashMap<u32, Vec<f32>>,
    /// paradas das linhas (id do GTFS ou da edição, nome) e índice por id; passagens por (parada, linha)
    stop_ids: Vec<String>,
    stop_names: Vec<String>,
    stop_id_of: std::collections::HashMap<String, u32>,
    stop_hw: std::collections::HashMap<(u32, u32), bus::StopLineHw>,
    /// ônibus em cada baia (pela parada)
    bay_occ: std::collections::HashMap<u32, u8>,
    last_spawn: usize,
    /// por veículo, acumulados da viagem do ônibus (embarcando, parado fora de parada, intervalo programado)
    bacc: Vec<[f32; 3]>,
    /// corredor de motos: `corr_ok[l]` = há corredor entre as faixas `l` e `l + 1`; motos em cada corredor (ordenadas
    /// por `s`, fora das listas das faixas), bits dos corredores ocupados e ponta de faixa com semáforo
    corr_ok: Vec<bool>,
    /// contramão (fase 9): para cada faixa de contramão, as faixas reais do lado da borda; para cada uma destas, a de
    /// contramão ao lado (`NONE` se não há)
    contra_adj: Vec<Vec<u32>>,
    contra_by: Vec<u32>,
    corr_veh: Vec<Vec<u32>>,
    corr_bits: Vec<u64>,
    end_sig: Vec<bool>,
    corr_act: Vec<u32>,
}

impl Sim {
    pub fn new(net: &Net, init: &SimInit) -> Result<Sim, String> {
        Sim::new_ext(net, init, false)
    }

    /// Com `route_ext`, as árvores iniciais das zonas ficam vazias para outro worker calcular (`init_put`); o que
    /// faltar no 1º passo é calculado aqui. Sem, é igual a `new`.
    pub fn new_ext(net: &Net, init: &SimInit, route_ext: bool) -> Result<Sim, String> {
        if net.conns.is_empty() {
            return Err("conexões não construídas".into());
        }
        let nl = net.lanes.len();
        // ---- faixas
        let mut lanes: Vec<LaneRt> = Vec::with_capacity(nl);
        for (li, l) in net.lanes.iter().enumerate() {
            let s = &net.segs[l.seg as usize];
            let len = ((s.poly.length() - s.cut_from - s.cut_to) as f32).max(1.0);
            let to_node = l.to;
            let end_id = l.seg * 2 + if l.dir == 0 { 1 } else { 0 };
            lanes.push(LaneRt {
                seg: l.seg,
                dir: l.dir,
                idx: l.idx,
                len,
                off: s.lane_off(l.dir, l.idx) as f32,
                a0: if l.dir == 0 { s.cut_from as f32 } else { (s.poly.length() - s.cut_to) as f32 },
                to_node,
                end_id,
                bus: l.bus,
                vfree: free_speed(s),
                rank: approach_rank(net, end_id),
                stop: false,
                ring: s.roundabout,
                dirseg: l.seg * 2 + l.dir as u32,
                conns: Vec::new(),
                contra: false,
            });
            let _ = li;
        }
        // ---- placas de preferência do usuário: preferencial vence tudo, pare/dê a preferência cedem a todos
        if !init.prios.is_empty() {
            for l in lanes.iter_mut() {
                let osm = net.nodes[l.to_node as usize].osm_id;
                let key = approach_key(net, l.to_node, l.end_id);
                match init.prios.get(&format!("{osm}|{key}")) {
                    Some(1) => l.rank = -1,
                    Some(2) => l.rank = 100,
                    Some(3) => {
                        l.rank = 100;
                        l.stop = true;
                    }
                    _ => {}
                }
            }
        }
        // ---- contramão de motos (fase 9): faixas só da simulação, depois das da rede
        let contra = if init.params.moto_contra_pct > 0.0 { contra::plan(net, &lanes) } else { Vec::new() };
        let mut contra_adj: Vec<(u32, Vec<u32>)> = Vec::with_capacity(contra.len());
        let mut contra_links = Vec::with_capacity(contra.len());
        for c in contra {
            contra_adj.push((lanes.len() as u32, c.adj));
            contra_links.push((lanes.len() as u32, c.ins, c.outs));
            lanes.push(c.lane);
        }
        let nl = lanes.len();
        // ---- conversões ligadas
        let mut conns: Vec<ConnRt> = Vec::new();
        let mut node_conns: Vec<Vec<u32>> = vec![Vec::new(); net.nodes.len()];
        let mut lane_in: Vec<Vec<u32>> = vec![Vec::new(); lanes.len()];
        // as só de ônibus (com linhas) vêm depois das ligadas, para os ids das ligadas não mudarem
        let with_bus = init.params.bus_lines && !init.bus.is_empty();
        let mut n_car_conns = 0;
        for c in net.conns.iter().filter(|c| c.state == CONN_ALLOWED).chain(net.conns.iter().filter(|c| with_bus && c.state == CONN_BUS)) {
            if c.state == CONN_ALLOWED {
                n_car_conns += 1;
            }
            let (fl_vfree, fl_rank, fl_ring, fl_end) = {
                let fl = &lanes[c.from_lane as usize];
                (fl.vfree, fl.rank, fl.ring, fl.end_id)
            };
            let pts: Vec<V2> = (0..=8).map(|i| bez8(&c.curve, i as f32 / 8.0)).collect();
            let len = pts.windows(2).map(|w| len_v(sub(w[1], w[0]))).sum::<f64>() as f32;
            let vturn = match c.kind {
                K_STRAIGHT => fl_vfree.min(13.0),
                K_RIGHT => 6.5,
                K_LEFT => 5.5,
                _ => 3.5,
            };
            let eid = (nl + conns.len()) as u32;
            lanes[c.from_lane as usize].conns.push(eid);
            node_conns[c.node as usize].push(eid);
            lane_in[c.to_lane as usize].push(eid);
            conns.push(ConnRt {
                node: c.node,
                from: c.from_lane,
                to: c.to_lane,
                kind: c.kind,
                len: len.max(0.5),
                curve: c.curve,
                pen: route::turn_penalty(net, c.kind, c.node),
                jpen: route::junction_penalty(net, c.node),
                vturn,
                rank: fl_rank,
                ring: fl_ring,
                u_me: net.outward(fl_end),
                bus_only: c.state == CONN_BUS,
                moto_only: false,
            });
        }
        // contramão: entradas (só da parcela, fora do roteador) e saídas
        for (cl, ins, outs) in contra_links {
            let links = ins.into_iter().map(|(n, f, k, c)| (n, f, cl, k, c, true)).chain(outs.into_iter().map(|(n, t, k, c)| (n, cl, t, k, c, false)));
            for (node, from, to, kind, curve, entry) in links {
                let fl = &lanes[from as usize];
                let pts: Vec<V2> = (0..=8).map(|i| bez8(&curve, i as f32 / 8.0)).collect();
                let len = pts.windows(2).map(|w| len_v(sub(w[1], w[0]))).sum::<f64>() as f32;
                let vturn = match kind {
                    K_STRAIGHT => fl.vfree.min(13.0),
                    K_RIGHT => 6.5,
                    K_LEFT => 5.5,
                    _ => 3.5,
                }
                .min(contra::CONTRA_V);
                let eid = (nl + conns.len()) as u32;
                let (ring, fl_end) = (fl.ring, fl.end_id);
                lanes[from as usize].conns.push(eid);
                node_conns[node as usize].push(eid);
                lane_in[to as usize].push(eid);
                conns.push(ConnRt {
                    node,
                    from,
                    to,
                    kind,
                    len: len.max(0.5),
                    curve,
                    pen: route::turn_penalty(net, kind, node),
                    jpen: route::junction_penalty(net, node),
                    vturn,
                    // na contramão cede a todos, na entrada e na saída
                    rank: 100,
                    ring,
                    u_me: net.outward(fl_end),
                    bus_only: false,
                    moto_only: entry,
                });
            }
        }
        let ne = lanes.len() + conns.len();

        // ---- zonas: nós de destino e portões de origem
        let nz = init.zones.len();
        let mut sink = Vec::with_capacity(nz);
        let mut gates = Vec::with_capacity(nz);
        for z in &init.zones {
            let ip = demand::InPoly::new(&z.poly);
            let inside: Vec<bool> = net.nodes.iter().map(|n| z.poly.len() >= 3 && ip.contains(n.pos)).collect();
            let mut g = Vec::new();
            for (li, l) in net.lanes.iter().enumerate() {
                let s = &net.segs[l.seg as usize];
                // portais da divisa nascem na via que entra no mapa, mesmo que seja via expressa (BR-101, BR-232)
                if inside[l.from as usize] && !s.roundabout && !l.bus && (z.gateway || s.hw > HW_TRUNK) && lanes[li].len > 12.0 {
                    g.push(li as u32);
                }
            }
            sink.push(inside);
            gates.push(g);
        }

        // ---- roteamento por faixa: conversões ligadas + trocas de faixa
        let lane_len: Vec<f32> = lanes.iter().map(|l| l.len).collect();
        let lane_speed: Vec<f32> = lanes.iter().map(|l| l.vfree).collect();
        // as ligadas primeiro (os índices delas no roteador são os ids, para a penalidade viva), depois as saídas da contramão
        let conn_list: Vec<(u32, u32, f32)> =
            conns[..n_car_conns].iter().chain(conns[n_car_conns..].iter().filter(|c| !c.bus_only && !c.moto_only)).map(|c| (c.from, c.to, c.pen)).collect();
        let lane_key: Vec<(u32, u8)> = lanes.iter().map(|l| (l.seg, if l.contra { 2 } else { l.dir })).collect();
        let lrouter = LaneRouter::new(&lane_key, &lane_len, &lane_speed, &conn_list);
        // faixas internas de cada zona (as duas pontas dentro dela) e árvore até a zona inteira
        let mut lane_zone = vec![u16::MAX; nl];
        let mut lane_local = vec![u32::MAX; nl];
        let mut zone_lanes: Vec<Vec<u32>> = vec![Vec::new(); nz];
        for (li, l) in net.lanes.iter().enumerate() {
            if let Some(z) = sink.iter().position(|sk| sk[l.from as usize] && sk[l.to as usize]) {
                lane_zone[li] = z as u16;
                lane_local[li] = zone_lanes[z].len() as u32;
                zone_lanes[z].push(li as u32);
            }
        }
        let mut incoming = vec![false; net.nodes.len()];
        for l in &lanes {
            if !l.bus {
                incoming[l.to_node as usize] = true;
            }
        }
        let mut zone_dist: Vec<Vec<f32>> = Vec::with_capacity(nz);
        let mut zone_tl: Vec<Vec<u32>> = Vec::with_capacity(nz);
        let mut zone_cand: Vec<Vec<u32>> = Vec::with_capacity(nz);
        for (z, sk) in sink.iter().enumerate() {
            let targets: Vec<u32> = (0..nl as u32).filter(|&l| sk[lanes[l as usize].to_node as usize] && !lanes[l as usize].bus).collect();
            let mut dd = Vec::new();
            if !route_ext {
                lrouter.tree(&targets, &mut dd);
            }
            zone_dist.push(dd);
            zone_tl.push(targets);
            // candidatos: nós onde chega alguma faixa interna da zona (dá para alcançá-los por dentro); senão, qualquer nó dela com entrada
            let mut cand: Vec<u32> = zone_lanes[z].iter().filter(|&&l| !lanes[l as usize].bus).map(|&l| lanes[l as usize].to_node).collect();
            cand.sort_unstable();
            cand.dedup();
            if cand.is_empty() {
                cand = (0..net.nodes.len() as u32).filter(|&n| sk[n as usize] && incoming[n as usize]).collect();
            }
            zone_cand.push(cand);
        }
        let lane_w = lrouter.change.clone();
        let gate_cum: Vec<Vec<f32>> = gates
            .iter()
            .map(|g: &Vec<u32>| {
                let mut a = 0.0f32;
                g.iter().map(|&l| { a += lanes[l as usize].len; a }).collect()
            })
            .collect();

        // ---- semáforos
        let mut sigs = Vec::new();
        for s in &net.signals {
            let phases: Vec<(f64, f64, f64, Vec<u32>)> = s.phases.iter().map(|p| (p.green as f64, p.yellow as f64, p.all_red as f64, p.ends.clone())).collect();
            let cycle = phases.iter().map(|p| p.0 + p.1 + p.2).sum();
            sigs.push(SigRt { offset: s.offset as f64, cycle, phases });
        }

        let mut sim = Sim {
            time: init.params.hour.rem_euclid(24.0) * 3600.0,
            dt: 0.2,
            stats: Stats::default(),
            nl,
            lanes,
            conns,
            eh: Vec::new(),
            occ_bits: vec![0; ne.div_ceil(64)],
            active: Vec::new(),
            node_conns,
            lane_in,
            sc: Vec::new(),
            sc_memo: Vec::new(),
            lazy_built: [0; 2],
            zver: vec![0; nz],
            sc_off: Vec::new(),
            lin: Vec::new(),
            lin_off: Vec::new(),
            lc_prev: Vec::new(),
            lc_occ: Vec::new(),
            seen_conns: Vec::new(),
            conf_flat: Vec::new(),
            conn_pens: Vec::new(),
            zone_free: Vec::new(),
            zone_dist,
            zone_tl,
            route_batch: None,
            route_ext,
            route_out: false,
            tree_at: Vec::new(),
            to_zone: vec![0; nz],
            reroutes: 0,
            conn_delay: Vec::new(),
            conn_seen: Vec::new(),
            live_pen: Vec::new(),
            targets: Vec::new(),
            target_of: Default::default(),
            zone_targets: vec![Vec::new(); nz],
            zone_cand,
            zone_ends: Vec::new(),
            zone_lanes,
            lane_zone,
            lane_local,
            lrouter,
            local_used: 0,
            lane_w,
            overlap_prev: Default::default(),
            overlap_log: None,
            hist: Vec::new(),
            t_due: Vec::new(),
            t_req: Vec::new(),
            entry_stats: vec![(0.0, 0.0, 0); nz],
            zone_ids: init.zones.iter().map(|z| z.id).collect(),
            zone_poly: init.zones.iter().map(|z| z.poly.clone()).collect(),
            zone_gateway: init.zones.iter().map(|z| z.gateway).collect(),
            zone_profile: init.zones.iter().map(|z| z.profile.clone()).collect(),
            zone_gen: init.zones.iter().map(|z| z.gen).collect(),
            zone_attr: init.zones.iter().map(|z| z.attr).collect(),
            sink,
            gate_cum,
            gates,
            params: init.params.clone(),
            rate: vec![vec![0.0; nz]; nz],
            next_spawn: vec![vec![f64::INFINITY; nz]; nz],
            pending: vec![Default::default(); nl],
            pend_gates: Vec::new(),
            row_next: vec![f64::INFINITY; nz],
            rng: Rng::new(init.params.seed),
            rate_m: vec![vec![0.0; nz]; nz],
            next_spawn_m: vec![vec![f64::INFINITY; nz]; nz],
            row_next_m: vec![f64::INFINITY; nz],
            rng_moto: Rng::new(init.params.seed ^ 0x4D07_0B1C_E5EE_D000),
            next_matrix_at: 0.0,
            matrix_refreshes: 0,
            dem: None,
            sigs,
            end_state: vec![0; net.segs.len() * 2],
            green_age: vec![0.0; net.segs.len() * 2],
            red_age: vec![0.0; net.segs.len() * 2],
            sig_ends: Vec::new(),
            alive: Vec::new(),
            free: Vec::new(),
            veh: Vec::new(),
            vex: Vec::new(),
            t_spawn: Vec::new(),
            wants: Vec::new(),
            want_lane: vec![false; nl],
            movers: Vec::new(),
            at_end: Vec::new(),
            inside: Vec::new(),
            overlap_now: Default::default(),
            occ_skipped: false,
            tick: 0,
            multi: Vec::new(),
            n_alive: 0,
            metrics: metrics::Metrics::new(net.segs.len() * 2, net.nodes.len(), nz),
            t_free: Vec::new(),
            start_time: 0.0,
            prof: [0.0; 7],
            red_log: Vec::new(),
            n_car_conns,
            bus_plans: Vec::new(),
            bus_lines: Vec::new(),
            bus_deps: Vec::new(),
            bus_next: 0,
            bus_queue: Default::default(),
            bus_hour: [0.0; 24],
            stop_last: Vec::new(),
            lane_stops: Default::default(),
            stop_ids: Vec::new(),
            stop_names: Vec::new(),
            stop_id_of: Default::default(),
            stop_hw: Default::default(),
            bay_occ: Default::default(),
            last_spawn: 0,
            bacc: Vec::new(),
            corr_ok: Vec::new(),
            contra_adj: {
                let mut v = vec![Vec::new(); nl];
                for (cl, adj) in &contra_adj {
                    v[*cl as usize] = adj.clone();
                }
                v
            },
            contra_by: {
                let mut v = vec![NONE; nl];
                for (cl, adj) in &contra_adj {
                    for &a in adj {
                        v[a as usize] = *cl;
                    }
                }
                v
            },
            corr_veh: vec![Vec::new(); nl],
            corr_bits: vec![0; nl.div_ceil(64)],
            end_sig: vec![false; net.segs.len() * 2],
            corr_act: Vec::new(),
        };
        sim.start_time = sim.time;
        sim.tree_at = vec![sim.time; nz];
        let nc = sim.conns.len();
        sim.conn_delay = vec![0.0; nc];
        sim.conn_seen = vec![f32::NEG_INFINITY; nc];
        sim.live_pen = sim.conns.iter().map(|c| c.pen).collect();
        let mut ends: Vec<u32> = sim.sigs.iter().flat_map(|sg| sg.phases.iter().flat_map(|p| p.3.iter().copied())).collect();
        ends.sort_unstable();
        ends.dedup();
        for &e in &ends {
            sim.end_sig[e as usize] = true;
        }
        sim.sig_ends = ends;
        sim.corr_ok = (0..nl)
            .map(|l| {
                let a = &sim.lanes[l];
                l + 1 < nl && {
                    let b = &sim.lanes[l + 1];
                    b.seg == a.seg && b.dir == a.dir && !a.bus && !b.bus && (a.off - b.off).abs() >= CORR_MIN_W
                }
            })
            .collect();
        sim.build_sc();
        if with_bus {
            sim.init_buses(net, &init.bus);
        }
        if !route_ext || sim.init_missing() == 0 {
            sim.finish_init(net);
        }
        Ok(sim)
    }

    /// Árvores iniciais prontas: cópia de fluxo livre e matriz OD (que usa o tempo livre entre zonas).
    fn finish_init(&mut self, net: &Net) {
        if self.params.reroute {
            self.zone_free = self.zone_dist.iter().map(|d| d.iter().map(|&x| enc_t(x)).collect()).collect();
            for v in &mut self.zver {
                *v = v.wrapping_add(1);
            }
        }
        self.refresh_matrix(net);
    }

    /// Zonas cuja árvore inicial ainda falta (só com `route_ext`).
    pub fn init_missing(&self) -> usize {
        self.zone_dist.iter().filter(|d| d.is_empty()).count()
    }

    pub fn zone_count(&self) -> usize {
        self.zone_ids.len()
    }

    /// Faixas-alvo da zona `z` (onde a árvore começa).
    pub fn zone_targets(&self, z: usize) -> &[u32] {
        &self.zone_tl[z]
    }

    /// Grafo do roteador por faixa, para uma cópia em outro worker (`LaneRouter::from_bytes`).
    pub fn router_bytes(&self) -> Vec<u8> {
        self.lrouter.to_bytes()
    }

    /// Árvore inicial da zona `z` calculada fora. A última que chega fecha a inicialização.
    pub fn init_put(&mut self, net: &Net, z: usize, tree: Vec<f32>) {
        if z >= self.zone_dist.len() || !self.zone_dist[z].is_empty() || tree.len() != self.nl {
            return;
        }
        self.zone_dist[z] = tree;
        self.zver[z] = self.zver[z].wrapping_add(1);
        if self.init_missing() == 0 {
            self.finish_init(net);
        }
    }

    /// Calcula aqui as árvores iniciais que não chegaram.
    fn init_fill(&mut self, net: &Net) {
        for z in 0..self.zone_dist.len() {
            if self.zone_dist[z].is_empty() {
                let mut d = Vec::new();
                self.lrouter.tree(&self.zone_tl[z], &mut d);
                self.zone_dist[z] = d;
                self.zver[z] = self.zver[z].wrapping_add(1);
            }
        }
        self.finish_init(net);
    }

    // ------------------------------------------------------------------ demanda

    /// Tempo de viagem livre médio (min) entre duas zonas, pelo roteador.
    fn zone_minutes(&self, i: usize, j: usize) -> f64 {
        let g = &self.gates[i];
        if g.is_empty() {
            return 120.0;
        }
        let step = (g.len() / 8).max(1);
        let (mut sum, mut n) = (0.0, 0.0);
        for &l in g.iter().step_by(step) {
            // tempo livre (a árvore inicial, antes do trânsito medido)
            let d = if self.zone_free.is_empty() { self.zone_dist[j][l as usize] } else { dec_t(self.zone_free[j][l as usize]) };
            if d.is_finite() {
                sum += d as f64;
                n += 1.0;
            }
        }
        if n == 0.0 {
            120.0
        } else {
            sum / n / 60.0
        }
    }

    /// Monta (uma vez) o que a demanda reaproveita entre recálculos: zonas, geometria resolvida sobre a rede e as
    /// matrizes fixadas por índice.
    fn demand_cache(&mut self, net: &Net) {
        if self.dem.is_some() {
            return;
        }
        let nz = self.zone_ids.len();
        let zones: Vec<demand::ZoneIn> = (0..nz)
            .map(|i| demand::ZoneIn { id: self.zone_ids[i], poly: self.zone_poly[i].clone(), gen: self.zone_gen[i], attr: self.zone_attr[i], profile: self.zone_profile[i].clone(), gateway: self.zone_gateway[i] })
            .collect();
        let mids = demand::seg_mids(net);
        let statics = zones.iter().map(|z| demand::zone_static(net, &mids, z)).collect();
        let idx: std::collections::HashMap<i64, usize> = self.zone_ids.iter().enumerate().map(|(i, &z)| (z, i)).collect();
        let h = &self.params.od_hourly;
        let car = (h.len() == 24).then(|| OdTable::build(h, &idx, true));
        let manual = if car.is_none() { demand::forced_cells(&zones, &self.params.od_manual) } else { Vec::new() };
        let hm = &self.params.od_hourly_moto;
        let moto = (hm.len() == 24).then(|| OdTable::build(hm, &idx, false));
        self.dem = Some(DemandCache { zones, statics, t: None, manual, car, moto });
    }

    /// Recalcula as taxas da matriz de motos (células fixas, sem modelo gravitacional).
    fn refresh_moto(&mut self) {
        let Some(table) = self.dem.as_ref().and_then(|d| d.moto.as_ref()) else { return };
        let hour = (self.time / 3600.0).rem_euclid(24.0);
        let nz = self.zone_ids.len();
        let mut m = vec![vec![0.0f64; nz]; nz];
        for (i, j, v) in table.at(hour) {
            if i == j && !self.params.intrazone {
                continue;
            }
            m[i][j] += v.max(0.0);
        }
        for i in 0..nz {
            for j in 0..nz {
                let new_rate = if self.gates[i].is_empty() { 0.0 } else { m[i][j] / 3600.0 };
                let old = self.rate_m[i][j];
                self.rate_m[i][j] = new_rate;
                if new_rate <= 0.0 {
                    self.next_spawn_m[i][j] = f64::INFINITY;
                } else if old <= 0.0 || !self.next_spawn_m[i][j].is_finite() {
                    self.next_spawn_m[i][j] = self.time + self.rng_moto.exp(new_rate);
                } else if (new_rate - old).abs() > 1e-12 {
                    let remaining = (self.next_spawn_m[i][j] - self.time).max(0.0);
                    self.next_spawn_m[i][j] = self.time + remaining * old / new_rate;
                }
            }
        }
        for i in 0..nz {
            self.row_next_m[i] = self.next_spawn_m[i].iter().copied().fold(f64::INFINITY, f64::min);
        }
    }

    /// Recalcula a matriz OD para a hora atual e as taxas de chegada.
    fn refresh_matrix(&mut self, net: &Net) {
        self.matrix_refreshes += 1;
        self.demand_cache(net);
        let hour = (self.time / 3600.0).rem_euclid(24.0);
        let mut dem = self.dem.take().unwrap();
        let t = match dem.t.take() {
            Some(t) => t,
            None => {
                let me: &Sim = self;
                demand::travel_matrix(&dem.statics, &|i, j, _c| me.zone_minutes(i, j))
            }
        };
        // células fixadas na hora: fatia horária (interpolada como o perfil das zonas) ou `od_manual`
        let hourly;
        let forced = match &dem.car {
            Some(table) => {
                let nz = dem.zones.len();
                let mut f = vec![vec![None; nz]; nz];
                for (i, j, v) in table.at(hour) {
                    f[i][j] = Some(v);
                }
                hourly = f;
                &hourly
            }
            None => &dem.manual,
        };
        let (_, matrix) = demand::resolve_with(&dem.statics, &dem.zones, hour, self.params.beta, self.params.intrazone, forced, &t);
        // com a cópia de fluxo livre os tempos não mudam mais
        if !self.zone_free.is_empty() {
            dem.t = Some(t);
        }
        self.dem = Some(dem);
        let nz = self.zone_ids.len();
        for i in 0..nz {
            for j in 0..nz {
                let veh_h = if self.gates[i].is_empty() { 0.0 } else { matrix[i][j] };
                let new_rate = veh_h / 3600.0;
                let old = self.rate[i][j];
                self.rate[i][j] = new_rate;
                // reprograma o próximo nascimento quando a taxa muda
                if new_rate <= 0.0 {
                    self.next_spawn[i][j] = f64::INFINITY;
                } else if old <= 0.0 || !self.next_spawn[i][j].is_finite() {
                    self.next_spawn[i][j] = self.time + self.rng.exp(new_rate);
                } else if (new_rate - old).abs() > 1e-12 {
                    let remaining = (self.next_spawn[i][j] - self.time).max(0.0);
                    self.next_spawn[i][j] = self.time + remaining * old / new_rate;
                }
            }
        }
        self.next_matrix_at = self.time + 600.0;
        for i in 0..nz {
            self.row_next[i] = self.next_spawn[i].iter().copied().fold(f64::INFINITY, f64::min);
        }
        self.refresh_moto();
    }

    // ------------------------------------------------------------------ rotas em tempo real

    /// Recalcula, em lotes, as árvores das zonas com o tempo medido em cada trecho (atraso por conversão e ocupação
    /// das faixas). Como o veículo escolhe a conversão a cada faixa olhando a árvore atual, quem usa app desvia no
    /// caminho. O lote pedido num passo é instalado `ROUTE_LAG` passos depois; enquanto isso pode ser calculado em
    /// outro worker (`route_take`/`route_put`).
    fn route_step(&mut self) {
        let nz = self.zone_dist.len();
        if !self.params.reroute || nz == 0 {
            return;
        }
        if self.route_batch.as_ref().is_some_and(|b| self.tick >= b.due) {
            let mut b = self.route_batch.take().unwrap();
            for (k, &z) in b.zones.iter().enumerate() {
                // sem resposta de fora: calcula aqui, com os mesmos pesos (só mudam no próximo pedido)
                let tree = b.trees[k].take().unwrap_or_else(|| {
                    let mut d = Vec::new();
                    self.lrouter.tree(&self.zone_tl[z as usize], &mut d);
                    d
                });
                self.zone_dist[z as usize] = tree;
                self.zver[z as usize] = self.zver[z as usize].wrapping_add(1);
                self.tree_at[z as usize] = self.time;
                self.reroutes += 1;
            }
            self.route_out = false;
        }
        // árvores por janela de `ROUTE_LAG` passos (cada árvore percorre ~todas as faixas)
        let budget = (nz * self.nl / 900).clamp(ROUTE_BUDGET_MIN, ROUTE_BUDGET_MAX) as f64;
        let per_lag = ROUTE_LAG as f64 * budget / self.nl.max(1) as f64;
        let (every, n) = if per_lag >= 1.0 {
            (ROUTE_LAG, (per_lag.round() as usize).clamp(1, nz.min(ROUTE_BATCH_MAX)))
        } else {
            ((ROUTE_LAG as f64 / per_lag).round() as u64, 1)
        };
        if self.route_batch.is_none() && self.tick > 0 && self.tick % every == 0 {
            // pesos do momento: faixa em fluxo livre + atraso medido de cada conversão (o atraso já inclui a
            // lentidão no trecho de quem fez aquela manobra, então não se soma também a velocidade do trecho)
            self.refresh_live_pen();
            // as zonas com a árvore mais velha, pesadas pela raiz de quem está indo para lá: minimiza a idade média
            // da árvore que os veículos usam (zona vazia também é recalculada, só com menos frequência)
            let score = |z: usize| (self.time - self.tree_at[z]) * (1.0 + self.to_zone[z] as f64).sqrt();
            let mut order: Vec<usize> = (0..nz).collect();
            order.sort_by(|&a, &b| score(b).total_cmp(&score(a)).then(a.cmp(&b)));
            let zones: Vec<u32> = order[..n].iter().map(|&z| z as u32).collect();
            let trees = if self.route_ext {
                vec![None; n]
            } else {
                zones
                    .iter()
                    .map(|&z| {
                        let mut d = Vec::new();
                        self.lrouter.tree(&self.zone_tl[z as usize], &mut d);
                        Some(d)
                    })
                    .collect()
            };
            self.route_out = self.route_ext;
            self.route_batch = Some(RouteBatch { zones, trees, due: self.tick + ROUTE_LAG });
        }
    }

    /// Lote recém-pedido para calcular fora (uma vez): zonas, penalidade de cada conversão e multiplicador de troca
    /// de faixa. Vazio se não há pedido novo.
    pub fn route_take(&mut self) -> Option<(Vec<u32>, &[f32], &[f32])> {
        if !self.route_out {
            return None;
        }
        self.route_out = false;
        let zones = self.route_batch.as_ref()?.zones.clone();
        Some((zones, &self.live_pen[..self.n_car_conns], &self.lrouter.change_mul))
    }

    /// Árvore de uma zona do lote pendente, calculada fora.
    pub fn route_put(&mut self, z: u32, tree: Vec<f32>) {
        if tree.len() != self.nl {
            return;
        }
        if let Some(b) = self.route_batch.as_mut() {
            if let Some(k) = b.zones.iter().position(|&x| x == z) {
                b.trees[k] = Some(tree);
            }
        }
    }

    /// O próximo passo instala um lote que ainda não chegou inteiro (quem calcula fora deve esperar antes de chamar
    /// `step`, senão as que faltam são calculadas aqui) ou ainda faltam árvores iniciais.
    pub fn route_wait(&self) -> bool {
        if self.zone_dist.iter().any(|d| d.is_empty()) {
            return true;
        }
        self.route_batch.as_ref().is_some_and(|b| self.tick >= b.due && b.trees.iter().any(|t| t.is_none()))
    }

    /// Idade média (s) da árvore de rotas usada pelos veículos em circulação (cada um pesa a da sua zona de destino).
    pub fn route_age(&self) -> f64 {
        let n: u64 = self.to_zone.iter().map(|&k| k as u64).sum();
        if n == 0 {
            return 0.0;
        }
        self.to_zone.iter().zip(&self.tree_at).map(|(&k, &t)| k as f64 * (self.time - t)).sum::<f64>() / n as f64
    }

    /// Motos na rede agora.
    pub fn motos_alive(&self) -> usize {
        (0..self.alive.len()).filter(|&i| self.alive[i] && self.veh[i].kind == KIND_MOTO).count()
    }

    /// Diagnóstico das entradas por zona: espera média na fila de entrada, tempo médio até sair da faixa de nascimento,
    /// fila atual e faixas de origem.
    pub fn gate_report(&self, net: &Net) -> String {
        let _ = net;
        let mut out = String::new();
        for z in 0..self.zone_ids.len() {
            let (qw, lt, k) = self.entry_stats[z];
            let queued: usize = self.gates[z].iter().map(|&g| self.pending[g as usize].len()).sum();
            if k == 0 && queued == 0 {
                continue;
            }
            let on_gate: usize = self.gates[z].iter().map(|&g| self.eh[g as usize].list.len()).sum();
            out += &format!(
                "zona {}{}: {} saíram da faixa de origem, espera na fila {:.0} s, tempo na faixa de origem {:.0} s, fila agora {}, na faixa de origem agora {} ({} faixas de origem)\n",
                self.zone_ids[z],
                if self.zone_gateway[z] { " (portal)" } else { "" },
                k,
                if k > 0 { qw / k as f64 } else { 0.0 },
                if k > 0 { lt / k as f64 } else { 0.0 },
                queued,
                on_gate,
                self.gates[z].len()
            );
        }
        out
    }

    /// Tempo (s) para percorrer o resto da faixa `l` a partir de `s` em fluxo livre (mesma base do roteador).
    fn free_left(&self, l: usize, s: f32) -> f32 {
        let ln = &self.lanes[l];
        (ln.len - s).max(0.0) / (ln.vfree * 0.85)
    }

    /// Atraso de quem acabou de entrar na conversão `ci`: tempo na faixa além do de fluxo livre (fila, semáforo,
    /// brecha, lentidão no trecho). Média móvel por conversão.
    fn sample_conn_delay(&mut self, ci: usize, d: f32) {
        let d = d.clamp(0.0, 600.0);
        let now = self.time as f32;
        if self.conn_seen[ci].is_finite() {
            self.conn_delay[ci] = 0.75 * self.conn_delay[ci] + 0.25 * d;
        } else {
            self.conn_delay[ci] = d;
            self.seen_conns.push(ci as u32);
        }
        self.conn_seen[ci] = now;
    }

    /// Multiplicador do custo de trocar para a faixa `l`: cresce com a ocupação dela (fila = difícil de entrar).
    fn lc_mul(&self, l: usize) -> f32 {
        let occ = (self.eh[l].list.len() as f32 * 7.0 / self.eh[l].len.max(7.0)).min(1.0);
        1.0 + LC_OCC_K * occ
    }

    /// Penalidade viva de cada conversão = manobra + atraso medido (ou a espera típica do cruzamento sem dados).
    /// Quem está parado agora na frente da fila também conta (fila que ainda não escoou ninguém).
    fn refresh_live_pen(&mut self) {
        let now = self.time as f32;
        // só as faixas ocupadas (pelo espelho `occ_bits`): nas vazias não há fila e o multiplicador de troca é 1
        let mut occ = std::mem::take(&mut self.lc_occ);
        occ.clear();
        for (w, &bits) in self.occ_bits.iter().enumerate() {
            let mut b = bits;
            while b != 0 {
                let l = w * 64 + b.trailing_zeros() as usize;
                if l >= self.nl {
                    break;
                }
                occ.push(l as u32);
                b &= b - 1;
            }
            if (w + 1) * 64 >= self.nl {
                break;
            }
        }
        for &l in &occ {
            let j = *self.eh[l as usize].list.last().unwrap() as usize;
            let cc = self.veh[j].choice;
            if cc != NONE && cc != SINK {
                let ci = cc as usize - self.nl;
                let ongoing = now - self.t_due[j];
                if ongoing > self.conn_delay[ci] {
                    self.conn_delay[ci] = ongoing.min(600.0);
                    if !self.conn_seen[ci].is_finite() {
                        self.conn_seen[ci] = now;
                        self.seen_conns.push(ci as u32);
                    }
                }
            }
        }
        // vazias desde a última vez voltam a 1 (= `lc_mul` de faixa vazia); as ocupadas recebem o valor atual
        for &l in &self.lc_prev {
            self.lrouter.change_mul[l as usize] = 1.0;
        }
        for &l in &occ {
            let m = self.lc_mul(l as usize);
            self.lrouter.change_mul[l as usize] = m;
        }
        self.lc_occ = std::mem::replace(&mut self.lc_prev, occ);
        // só as conversões já medidas: nas demais a penalidade continua a fixa (`c.pen`, valor inicial de `live_pen`
        // e do roteador)
        for k in 0..self.seen_conns.len() {
            let ci = self.seen_conns[k] as usize;
            if ci >= self.n_car_conns {
                continue;
            }
            let (base, jpen) = self.conn_pens[ci];
            let age = now - self.conn_seen[ci];
            // sem ninguém passando há tempo, a medição perde valor e volta ao típico
            let w = if age <= 60.0 { 1.0 } else { (-(age - 60.0) / 300.0).exp() };
            let pen = base + w * self.conn_delay[ci] + (1.0 - w) * jpen;
            self.live_pen[ci] = pen;
            self.lrouter.set_pen(ci, pen);
        }
    }

    // ------------------------------------------------------------------ semáforos

    fn update_signals(&mut self, net: &Net) {
        let _ = net;
        for &e in &self.sig_ends {
            self.end_state[e as usize] = 0;
        }
        let dt = self.dt;
        for sg in &self.sigs {
            if sg.cycle <= 0.0 {
                continue;
            }
            let mut r = rem_pos(self.time + sg.offset, sg.cycle);
            let mut active: Option<(usize, u8)> = None;
            for (pi, p) in sg.phases.iter().enumerate() {
                if r < p.0 {
                    active = Some((pi, 3));
                    break;
                }
                r -= p.0;
                if r < p.1 {
                    active = Some((pi, 2));
                    break;
                }
                r -= p.1;
                if r < p.2 {
                    break;
                }
                r -= p.2;
            }
            for (pi, p) in sg.phases.iter().enumerate() {
                for &e in &p.3 {
                    let st = match active {
                        Some((a, s)) if a == pi => s,
                        _ => 1,
                    };
                    self.end_state[e as usize] = st;
                }
            }
        }
        for &e in &self.sig_ends {
            let e = e as usize;
            if self.end_state[e] == 1 {
                self.red_age[e] += dt;
            } else {
                self.red_age[e] = 0.0;
            }
            if self.end_state[e] == 3 {
                self.green_age[e] += dt;
            } else {
                self.green_age[e] = 0.0;
            }
        }
    }

    // ------------------------------------------------------------------ veículos

    /// Sorteio das parcelas de comportamento da moto (fase 9), fora do PRNG: com 0 % nada muda.
    fn moto_parcels(&self, seed: u32) -> u8 {
        let p = &self.params;
        let mut b = 0;
        for (bit, key, pct) in [(MB_RED, 0x3ED0, p.moto_red_pct), (MB_BUS, 0xB05B, p.moto_bus_lane_pct), (MB_CONTRA, 0xC047, p.moto_contra_pct), (MB_FAST, 0xFA57, p.moto_corr_fast_pct)] {
            if pct > 0.0 && ((noise(seed, key) + 1.0) * 50.0) < pct as f32 {
                b |= bit;
            }
        }
        b
    }

    /// Nasce um veículo na faixa `lane` (ou numa vizinha do mesmo trecho). Ônibus de linha: `route` = plano, `dest`
    /// = `u16::MAX` (sem zona de destino).
    fn spawn_vehicle(&mut self, lane: u32, origin: u16, dest: u16, kind: u8, t_req: f32, route: u32) -> bool {
        let tree = if route != NONE {
            0
        } else {
            let Some(t) = self.pick_target(dest as usize, lane as usize) else { return false };
            t
        };
        let mut drv = Drv { tgt: tree as usize, app: (self.rng.f() as f64) < self.params.app_pct / 100.0, seed: self.rng.next() as u32, bus_ok: kind == KIND_BUS, contra: false, route, step: 0, stop_step: NONE, stop_lane: NONE };
        // sorteios por parcela fora do PRNG da simulação: com 0 % o resto da simulação não muda
        if kind == KIND_CAR && ((noise(drv.seed, 0xB05A) + 1.0) * 50.0) < self.params.bus_lane_car_pct as f32 {
            drv.bus_ok = true;
        }
        let mbeh = if kind == KIND_MOTO { self.moto_parcels(drv.seed) } else { 0 };
        if mbeh & MB_BUS != 0 {
            drv.bus_ok = true;
        }
        drv.contra = mbeh & MB_CONTRA != 0;
        if route != NONE {
            if let Some(st) = self.bus_plans[route as usize].stops.first().filter(|st| st.step == 0) {
                (drv.stop_step, drv.stop_lane) = (0, st.lane);
            }
        }
        // nasce na faixa do mesmo trecho que melhor leva ao destino escolhido
        let lane = {
            let (lo, hi) = self.lanes_of(lane as usize);
            let mut best = (f32::INFINITY, lane as usize);
            for cl in lo..hi {
                if !drv.bus_ok && self.lanes[cl].bus {
                    continue;
                }
                let c = self.stay_cost(drv, cl).0;
                if c < best.0 {
                    best = (c, cl);
                }
            }
            best.1 as u32
        };
        let l = &self.lanes[lane as usize];
        if !drv.bus_ok && l.bus {
            return false;
        }
        // moto na contramão ao lado (fase 9): espera ela sair
        if self.contra_by[lane as usize] != NONE && self.contra_busy(lane as usize) {
            return false;
        }
        let (vlen, tgap, amax, bcomf, vfac) = if kind == KIND_BUS {
            (12.0, self.rng.range(1.4, 1.8), self.rng.range(0.9, 1.2), self.rng.range(1.8, 2.4), self.rng.range(0.8, 0.95))
        } else if kind == KIND_MOTO {
            // moto (estimativas): curta, arranca mais forte, segue mais perto e anda um pouco acima do limite
            (self.rng.range(2.0, 2.3), self.rng.range(0.6, 1.0), self.rng.range(2.8, 3.8), self.rng.range(2.5, 3.5), self.rng.range(1.0, 1.2))
        } else {
            (self.rng.range(4.1, 4.9), self.rng.range(0.9, 1.5), self.rng.range(1.6, 2.6), self.rng.range(2.2, 3.4), self.rng.range(0.9, 1.15))
        };
        // posição de nascimento: em faixas longas, um ponto qualquer ao longo dela (não só logo após o cruzamento)
        let llen = self.eh[lane as usize].len;
        let mut s0 = vlen + 0.5;
        let mut placed = false;
        // ônibus de linha nasce no começo do caminho (antes das paradas dele)
        let attempts = if llen >= 45.0 && route == NONE { 4 } else { 1 };
        for k in 0..attempts {
            let cand = if llen >= 45.0 && k < attempts - 1 { self.rng.range((vlen + 12.0).min(llen * 0.4), llen - 12.0) } else { vlen + 0.5 };
            let list = &self.eh[lane as usize].list;
            let p = list.partition_point(|&j| self.veh[j as usize].s < cand);
            let lead_ok = list.get(p).map_or(true, |&j| {
                let j = j as usize;
                self.veh[j].s - self.veh[j].vlen - cand >= 6.0 + self.veh[j].v * 0.8
            });
            let foll_ok = if p > 0 {
                let f = list[p - 1] as usize;
                cand - vlen - self.veh[f].s >= 4.0 + self.veh[f].v * 1.0
            } else {
                true
            };
            let lead_ok = lead_ok && !(self.corr_beside(lane as usize) && self.corr_sliding_in(lane as usize, cand - vlen - 4.0, cand + 6.0));
            if lead_ok && foll_ok {
                s0 = cand;
                placed = true;
                break;
            }
        }
        if !placed {
            return false;
        }
        let id = match self.free.pop() {
            Some(i) => i as usize,
            None => {
                let i = self.alive.len();
                self.alive.push(false);
                self.veh.push(VEH_NEW);
                self.vex.push(VEX_NEW);
                self.t_spawn.push(0.0);
                self.t_free.push(0.0);
                self.t_due.push(0.0);
                self.t_req.push(0.0);
                self.sc_memo.push(std::array::from_fn(|_| std::cell::Cell::new(SC_MEMO_EMPTY)));
                self.bacc.push([0.0; 3]);
                i
            }
        };
        self.alive[id] = true;
        self.veh[id].edge = lane;
        self.veh[id].s = s0;
        self.veh[id].v = (self.eh[lane as usize].vmax * vfac * 0.4).min(8.0);
        self.veh[id].lat = 0.0;
        self.veh[id].kind = kind;
        self.veh[id].vlen = vlen;
        self.veh[id].vfac = vfac;
        self.veh[id].tgap = tgap;
        self.veh[id].amax = amax;
        self.veh[id].bcomf = bcomf;
        self.vex[id].amber_go = 0;
        self.vex[id].occ_go = 0;
        self.vex[id].dest = dest;
        if route == NONE {
            self.to_zone[dest as usize] += 1;
        }
        self.veh[id].route = route;
        self.vex[id].bstep = 0;
        self.vex[id].bstop = 0;
        self.vex[id].dwell = 0.0;
        self.vex[id].stop_at = f32::NAN;
        self.bacc[id] = [0.0; 3];
        self.vex[id].in_bay = 0;
        self.vex[id].corr = NONE;
        self.vex[id].bus_lane_ok = drv.bus_ok && kind != KIND_BUS;
        self.veh[id].moto_beh = mbeh;
        self.veh[id].stop_car = if kind == KIND_CAR && ((noise(drv.seed, 0x570B) + 1.0) * 50.0) < self.params.bus_stop_car_pct as f32 { 1 } else { 0 };
        self.vex[id].origin = origin;
        self.vex[id].rule_breaker = (self.rng.f() as f64) < self.params.illegal_pct / 100.0;
        // sorteio fora do PRNG da simulação: com 0 % o resto da simulação não muda
        self.vex[id].box_blocker = ((noise(drv.seed, 0xB0C5) + 1.0) * 50.0) < self.params.box_block_pct as f32;
        self.veh[id].held_box = false;
        self.veh[id].ahead_held = false;
        self.vex[id].tgt = tree;
        for m in &self.sc_memo[id] {
            m.set(SC_MEMO_EMPTY);
        }
        self.vex[id].app = drv.app;
        self.vex[id].pseed = drv.seed;
        self.t_free[id] = if route != NONE {
            self.bus_plans[route as usize].t_free
        } else {
            let d = self.dist(tree as usize, lane as usize, false);
            if d.is_finite() { d } else { 0.0 }
        };
        self.t_spawn[id] = self.time as f32;
        self.veh[id].wait = 0.0;
        self.vex[id].stop_ok = 0;
        self.veh[id].cool = self.rng.range(0.0, 2.0);
        self.vex[id].blink_to = NONE;
        self.veh[id].lc_why = 0;
        self.veh[id].mand = false;
        self.insert_sorted(lane, id);
        self.t_due[id] = self.time as f32 + self.free_left(lane as usize, s0);
        self.t_req[id] = t_req;
        self.vex[id].left_gate = false;
        self.metrics.entered(self.eh[lane as usize].node as usize);
        self.n_alive += 1;
        if route == NONE {
            self.stats.spawned += 1;
            if kind == KIND_MOTO {
                self.stats.moto_spawned += 1;
            }
        }
        self.last_spawn = id;
        self.choose_conn(id);
        true
    }

    /// Faixa de origem sorteada com probabilidade proporcional ao comprimento.
    fn pick_gate(&mut self, zone: usize) -> u32 {
        let cum = &self.gate_cum[zone];
        let total = cum.last().copied().unwrap_or(0.0);
        let r = self.rng.f() * total;
        let k = cum.partition_point(|&c| c <= r).min(cum.len() - 1);
        self.gates[zone][k]
    }

    fn zone_reaches(&self, zone: usize, lane: usize) -> bool {
        self.zone_dist[zone][lane].is_finite()
    }

    /// Cria o ponto de destino `node` da zona `z` (árvore local só com as faixas internas dela).
    fn make_target(&mut self, z: usize, node: u32) -> u32 {
        let members = &self.zone_lanes[z];
        let zid = z as u16;
        let ends: Vec<u32> = members.iter().zip(&self.zone_ends[z]).filter(|&(_, &n)| n == node).map(|(&l, _)| l).collect();
        let local_of = |l: u32| if self.lane_zone[l as usize] == zid { self.lane_local[l as usize] } else { NONE };
        let local = self.lrouter.tree_local(&ends, &local_of, members.len());
        self.lazy_built[0] += 1;
        let (sum, cnt) = local.iter().filter(|d| d.is_finite()).fold((0.0f64, 0usize), |a, &d| (a.0 + d as f64, a.1 + 1));
        let t = Target { node, zone: zid, mean: if cnt > 0 { (sum / cnt as f64) as f32 } else { 0.0 }, reach: cnt as f32 / local.len().max(1) as f32, local };
        self.local_used += t.local.len();
        let id = self.targets.len() as u32;
        self.targets.push(t);
        self.target_of.insert((zid, node), id);
        self.zone_targets[z].push(id);
        id
    }

    /// Sorteia o ponto de destino do veículo que vai nascer na faixa `lane` rumo à zona `dest`: um nó qualquer da
    /// zona, que fica o mesmo até o fim da viagem.
    fn pick_target(&mut self, dest: usize, lane: usize) -> Option<u32> {
        if !self.zone_dist[dest][lane].is_finite() {
            return None;
        }
        let nc = self.zone_cand[dest].len();
        if nc == 0 {
            return None;
        }
        if self.local_used > LOCAL_BUDGET && !self.zone_targets[dest].is_empty() {
            let k = self.rng.below(self.zone_targets[dest].len());
            return Some(self.zone_targets[dest][k]);
        }
        let mut last = None;
        for _ in 0..6 {
            let node = self.zone_cand[dest][self.rng.below(nc)];
            let id = match self.target_of.get(&(dest as u16, node)) {
                Some(&t) => t,
                None => self.make_target(dest, node),
            };
            last = Some(id);
            // evita pontos isolados do resto da zona
            if self.targets[id as usize].reach >= 0.3 {
                break;
            }
        }
        last
    }

    /// Tempo livre (s) da faixa `l` até o destino `tg`: pelo roteamento local dentro da zona; fora dela, até a zona mais o trecho interno típico.
    /// Árvore até a zona `z` na visão do motorista (tempo real ou fluxo livre).
    #[inline]
    fn zone_d(&self, z: usize, l: usize, live: bool) -> f32 {
        if live || self.zone_free.is_empty() { self.zone_dist[z][l] } else { dec_t(self.zone_free[z][l]) }
    }

    fn drv(&self, i: usize) -> Drv {
        let (route, step) = (self.veh[i].route, self.vex[i].bstep);
        let (mut stop_step, mut stop_lane) = (NONE, NONE);
        if route != NONE {
            if let Some(st) = self.bus_plans[route as usize].stops.get(self.vex[i].bstop as usize) {
                (stop_step, stop_lane) = (st.step, st.lane);
            }
        }
        Drv { tgt: self.vex[i].tgt as usize, app: self.vex[i].app, seed: self.vex[i].pseed, bus_ok: self.veh[i].kind == KIND_BUS || self.vex[i].bus_lane_ok, contra: self.veh[i].moto_beh & MB_CONTRA != 0, route, step, stop_step, stop_lane }
    }

    fn dist(&self, tg: usize, l: usize, live: bool) -> f32 {
        let t = &self.targets[tg];
        if self.lane_zone[l] == t.zone {
            let d = t.local[self.lane_local[l] as usize];
            if d.is_finite() {
                return d;
            }
        }
        let d = self.zone_d(t.zone as usize, l, live);
        if d.is_finite() { d + t.mean } else { d }
    }

    /// (id, instante de nascimento, nó de destino) dos veículos em circulação.
    pub fn vehicle_targets(&self) -> Vec<(usize, u32, u32)> {
        (0..self.alive.len()).filter(|&i| self.alive[i] && self.veh[i].route == NONE).map(|i| (i, self.t_spawn[i].to_bits(), self.targets[self.vex[i].tgt as usize].node)).collect()
    }

    fn remove_vehicle(&mut self, id: usize) {
        if self.vex[id].corr != NONE {
            self.corr_unlink(id);
        }
        let e = self.veh[id].edge as usize;
        if self.eh[e].list.contains(&(id as u32)) {
            self.unlink(e, id);
        }
        self.alive[id] = false;
        if self.veh[id].route == NONE {
            self.to_zone[self.vex[id].dest as usize] -= 1;
        }
        self.free.push(id as u32);
        self.n_alive -= 1;
    }

    /// A aresta `e` tem algum veículo (espelho de `!eh[e].list.is_empty()`, sem tocar na lista).
    #[inline]
    fn occ(&self, e: usize) -> bool {
        self.occ_bits[e / 64] & (1 << (e % 64)) != 0
    }

    /// Veículos da aresta `e`; vazia, sem tocar no registro dela (para arestas que quase sempre estão vazias).
    #[inline]
    fn vehs(&self, e: usize) -> &[u32] {
        if self.occ(e) { &self.eh[e].list } else { &[] }
    }

    fn insert_sorted(&mut self, edge: u32, id: usize) {
        let s = self.veh[id].s;
        let list = &self.eh[edge as usize].list;
        let pos = list.partition_point(|&j| self.veh[j as usize].s < s);
        self.eh[edge as usize].list.insert(pos, id as u32);
        self.occ_bits[edge as usize / 64] |= 1 << (edge % 64);
    }

    /// Tira o veículo `id` da lista da aresta `e` (ele precisa estar nela).
    fn unlink(&mut self, e: usize, id: usize) {
        let list = &mut self.eh[e].list;
        let p = list.iter().position(|&x| x as usize == id).unwrap();
        list.remove(p);
        if list.is_empty() {
            self.occ_bits[e / 64] &= !(1 << (e % 64));
        }
    }

    /// Monta a tabela compacta das conversões de saída por faixa (`sc`), na ordem de `lanes[l].conns`.
    fn build_sc(&mut self) {
        self.eh = self
            .lanes
            .iter()
            .enumerate()
            .map(|(e, l)| {
                let same = |k: usize| self.lanes[k].seg == l.seg && self.lanes[k].dir == l.dir;
                let (mut lo, mut hi) = (e, e + 1);
                while lo > 0 && same(lo - 1) {
                    lo -= 1;
                }
                while hi < self.nl && same(hi) {
                    hi += 1;
                }
                let fl = if l.contra { EF_CONTRA } else { 0 } | if l.bus { EF_BUS } else { 0 } | if l.stop { EF_STOP } else { 0 } | if self.contra_by[e] != NONE { EF_BY } else { 0 };
                EdgeHot { list: VehList::default(), len: l.len, vmax: l.vfree, vfrom: 0.0, to: l.to_node, from: l.end_id, node: l.dirseg, a: lo as u32, n: (hi - lo) as u16, fl }
            })
            .chain(self.conns.iter().map(|c| {
                let rival = self.lane_in[c.to as usize].iter().map(|&o| &self.conns[o as usize - self.nl]).any(|o| o.node == c.node && o.from != c.from);
                EdgeHot { list: VehList::default(), len: c.len, vmax: c.vturn, vfrom: self.lanes[c.from as usize].vfree, to: c.to, from: c.from, node: c.node, a: u32::MAX, n: 0, fl: if rival { EF_RIVAL } else { 0 } | if self.lanes[c.to as usize].len >= 30.0 { EF_TO_LONG } else { 0 } }
            }))
            .collect();
        self.zone_ends = self.zone_lanes.iter().map(|m| m.iter().map(|&l| if self.lanes[l as usize].bus { NONE } else { self.lanes[l as usize].to_node }).collect()).collect();
        self.conn_pens = self.conns.iter().map(|c| (c.pen - c.jpen, c.jpen)).collect();
        let mut sc = Vec::new();
        let mut off = Vec::with_capacity(self.nl + 1);
        for l in 0..self.nl {
            off.push(sc.len() as u32);
            for &c in &self.lanes[l].conns {
                let cn = &self.conns[c as usize - self.nl];
                let nx = cn.to as usize;
                let flags = if cn.bus_only { SC_BUS_ONLY } else { 0 } | if cn.moto_only { SC_MOTO_ONLY } else { 0 } | if self.lanes[nx].bus { SC_TO_BUS } else { 0 };
                sc.push(ScConn {
                    c,
                    to: cn.to,
                    pen: cn.pen + self.contra_pen(cn),
                    err_base: cn.pen + self.lrouter.time[nx],
                    dirseg: self.eh[nx].node,
                    lane_local: self.lane_local[nx],
                    zone: self.lane_zone[nx],
                    flags,
                });
            }
        }
        off.push(sc.len() as u32);
        self.sc = sc;
        self.sc_off = off;
        let mut lin = Vec::new();
        let mut lin_off = Vec::with_capacity(self.lane_in.len() + 1);
        for l in 0..self.lane_in.len() {
            lin_off.push(lin.len() as u32);
            lin.extend(self.lane_in[l].iter().map(|&o| {
                let oc = &self.conns[o as usize - self.nl];
                LinE { c: o, node: oc.node, from: oc.from, from_end: self.eh[oc.from as usize].from, rank: oc.rank }
            }));
        }
        lin_off.push(lin.len() as u32);
        self.lin = lin;
        self.lin_off = lin_off;
    }

    /// Melhor conversão da faixa `l` para o destino: (custo até a zona, conversão). Carros ignoram faixas de ônibus.
    /// `stay_cost` do veículo `i` (com `drv` = `self.drv(i)` ou derivado dele), reaproveitando o último cálculo da mesma
    /// faixa enquanto a árvore da zona de destino não mudar. Resultado idêntico ao `stay_cost`.
    #[inline]
    fn stay_cost_of(&self, i: usize, drv: Drv, l: usize) -> (f32, u32) {
        if drv.route != NONE {
            return self.stay_cost(drv, l);
        }
        // a zona do ponto de destino é a zona de destino do veículo (`pick_target`)
        let ver = self.zver[self.vex[i].dest as usize];
        let fl = drv.app as u8 | (drv.bus_ok as u8) << 1 | (drv.contra as u8) << 2;
        let cell = &self.sc_memo[i][l & (SC_MEMO_N - 1)];
        let m = cell.get();
        if m.l == l as u32 && m.tgt == drv.tgt as u32 && m.ver == ver && m.fl == fl {
            return (m.cost, m.conn);
        }
        let r = self.stay_cost(drv, l);
        cell.set(ScMemo { l: l as u32, tgt: drv.tgt as u32, ver, fl, cost: r.0, conn: r.1 });
        r
    }

    fn stay_cost(&self, drv: Drv, l: usize) -> (f32, u32) {
        if drv.route != NONE {
            return self.bus_stay(drv, l);
        }
        let tree = drv.tgt;
        let t = &self.targets[tree];
        let lane = &self.lanes[l];
        if lane.to_node == t.node {
            return (0.0, SINK);
        }
        if !drv.bus_ok && lane.bus {
            return (f32::INFINITY, NONE);
        }
        let z = t.zone as usize;
        let sigma = self.params.perception as f32;
        // quem pode seguir por dentro da zona até o ponto sempre prefere isso; senão vai rumo à zona
        let (mut local, mut other) = ((f32::INFINITY, NONE), (f32::INFINITY, NONE));
        let (lo, hi) = (self.sc_off[l] as usize, self.sc_off[l + 1] as usize);
        for k in &self.sc[lo..hi] {
            if k.flags & SC_BUS_ONLY != 0 || (k.flags & SC_MOTO_ONLY != 0 && !drv.contra) || (!drv.bus_ok && k.flags & SC_TO_BUS != 0) {
                continue;
            }
            let (c, nx) = (k.c, k.to as usize);
            // percepção: a próxima via parece um pouco mais rápida ou lenta para cada motorista (mesmo erro em
            // todas as faixas dela, para não inventar trocas de faixa entre faixas equivalentes)
            // a conversão imediata usa a penalidade fixa: o atraso medido nela inclui a espera do próprio veículo
            // (quem está na frente da fila); o atraso dos cruzamentos seguintes já está na árvore (`zone_d`)
            let pen = k.pen;
            let err = if sigma > 0.0 { sigma * noise(drv.seed, k.dirseg) * k.err_base } else { 0.0 };
            if k.zone == t.zone {
                let d = t.local[k.lane_local as usize];
                if d.is_finite() {
                    if pen + d + err < local.0 {
                        local = (pen + d + err, c);
                    }
                    continue;
                }
            }
            let d = pen + self.zone_d(z, nx, drv.app) + t.mean + err;
            if d < other.0 {
                other = (d, c);
            }
        }
        if local.1 != NONE {
            return local;
        }
        // chegou a um nó da zona de destino e não há caminho por dentro dela até o ponto sorteado: sai aqui (ex.: portal
        // da divisa que cobre as duas pistas — o ponto sorteado pode ser a ponta da outra pista, inalcançável)
        if self.sink[t.zone as usize][lane.to_node as usize] {
            return (0.0, SINK);
        }
        other
    }

    /// Escolhe a conversão da faixa atual com menor custo até o destino (se a faixa não leva ao destino por
    /// um caminho curto, ela leva por um mais longo: o veículo "dá a volta" em vez de empacar).
    fn choose_conn(&mut self, id: usize) {
        let e = self.veh[id].edge as usize;
        if e >= self.nl {
            return;
        }
        let (cost, c) = self.stay_cost_of(id, self.drv(id), e);
        self.veh[id].choice = if c == SINK {
            SINK
        } else if cost.is_finite() {
            c
        } else {
            NONE
        };
    }

    // ---- cruzamentos

    fn conflicts_of(&mut self, net: &Net, c: u32) -> std::ops::Range<usize> {
        let (a, n) = (self.eh[c as usize].a as usize, self.eh[c as usize].n as usize);
        if a != u32::MAX as usize {
            return a..a + n;
        }
        self.lazy_built[1] += 1;
        let me = &self.conns[c as usize - self.nl];
        let pts_me: Vec<V2> = (0..=12).map(|i| bez8(&me.curve, i as f32 / 12.0)).collect();
        let cum = |p: &[V2]| -> Vec<f64> {
            let mut a = vec![0.0];
            for w in p.windows(2) {
                a.push(a.last().unwrap() + len_v(sub(w[1], w[0])));
            }
            a
        };
        let cum_me = cum(&pts_me);
        let scale_me = me.len as f64 / cum_me.last().copied().unwrap_or(1.0).max(1e-6);
        let box_me = ctrl_box(&me.curve);
        let mut out = Vec::new();
        for &o in &self.node_conns[me.node as usize] {
            if o == c {
                continue;
            }
            let other = &self.conns[o as usize - self.nl];
            if other.from == me.from {
                continue; // divergem da mesma faixa
            }
            let (to, from, from_end) = (other.to, other.from, self.lanes[other.from as usize].end_id);
            let short = self.lanes[other.from as usize].len < SHORT_APPROACH;
            let (prio, prio_sig, same_rank) = (self.has_priority(me, other, false), self.has_priority(me, other, true), me.rank == other.rank);
            if other.to == me.to {
                out.push(Conflict { other: o, s_me: me.len, s_other: other.len, merge: true, w: 0.0, to, from, from_end, short, prio, prio_sig, same_rank });
                continue;
            }
            // a curva fica dentro do envoltório dos pontos de controle: caixas afastadas mais que a distância de
            // quase-conflito (+0,5 m de folga para o arredondamento em f32) não se cruzam nem passam perto
            let (bo, m) = (ctrl_box(&other.curve), NEAR_CONFLICT as f32 + 0.5);
            if bo[0] > box_me[2] + m || box_me[0] > bo[2] + m || bo[1] > box_me[3] + m || box_me[1] > bo[3] + m {
                continue;
            }
            let pts_o: Vec<V2> = (0..=12).map(|i| bez8(&other.curve, i as f32 / 12.0)).collect();
            let cum_o = cum(&pts_o);
            let scale_o = other.len as f64 / cum_o.last().copied().unwrap_or(1.0).max(1e-6);
            // todos os cruzamentos, não só o primeiro: duas curvas podem se cruzar duas vezes (ex.: esquerdas opostas,
            // em "S"). Viram uma área só, que cobre os dois pontos — com um ponto só, um lado freava num e batia no
            // outro; com dois separados, cada um podia ter a vez num deles e os dois ficavam se esperando
            let mut xs: Vec<(f32, f32, f32)> = Vec::new();
            for a in 0..pts_me.len() - 1 {
                for b in 0..pts_o.len() - 1 {
                    if let Some((t, u)) = seg_cross_t(pts_me[a], pts_me[a + 1], pts_o[b], pts_o[b + 1]) {
                        let s_me = ((cum_me[a] + t * (cum_me[a + 1] - cum_me[a])) * scale_me) as f32;
                        let s_o = ((cum_o[b] + u * (cum_o[b + 1] - cum_o[b])) * scale_o) as f32;
                        // quanto mais rasante o ângulo, mais longa a área comum às duas trajetórias
                        let (da, db) = (sub(pts_me[a + 1], pts_me[a]), sub(pts_o[b + 1], pts_o[b]));
                        let sin = (cross(da, db).abs() / (len_v(da) * len_v(db)).max(1e-9)) as f32;
                        let w = (OCC_HALF_W / sin.max(0.2)).clamp(OCC_HALF_W, 5.5);
                        xs.push((s_me, s_o, w));
                    }
                }
            }
            let found = !xs.is_empty();
            if found {
                let lo_me = xs.iter().map(|x| x.0).fold(f32::MAX, f32::min);
                let hi_me = xs.iter().map(|x| x.0).fold(f32::MIN, f32::max);
                let lo_o = xs.iter().map(|x| x.1).fold(f32::MAX, f32::min);
                let hi_o = xs.iter().map(|x| x.1).fold(f32::MIN, f32::max);
                let w = xs.iter().map(|x| x.2).fold(0.0, f32::max) + ((hi_me - lo_me).max(hi_o - lo_o)) / 2.0;
                out.push(Conflict { other: o, s_me: (lo_me + hi_me) / 2.0, s_other: (lo_o + hi_o) / 2.0, merge: false, w, to, from, from_end, short, prio, prio_sig, same_rank });
            }
            // não se cruzam, mas passam tão perto que as carrocerias se tocariam: conflito no ponto mais próximo
            if !found {
                let mut best = (f64::MAX, 0.0, 0.0);
                for (a, &p) in pts_me.iter().enumerate() {
                    for b in 0..pts_o.len() - 1 {
                        let (q0, q1) = (pts_o[b], pts_o[b + 1]);
                        let d = sub(q1, q0);
                        let t = (dot(sub(p, q0), d) / dot(d, d).max(1e-9)).clamp(0.0, 1.0);
                        let dd = len_v(sub(p, add(q0, mul(d, t))));
                        if dd < best.0 {
                            best = (dd, cum_me[a] * scale_me, (cum_o[b] + t * (cum_o[b + 1] - cum_o[b])) * scale_o);
                        }
                    }
                }
                // longe das pontas: perto do começo é o mesmo trecho de chegada; perto do fim, a mesma saída
                if best.0 < NEAR_CONFLICT && best.1 > 0.5 && best.2 > 0.5 && best.1 < me.len as f64 - 0.5 && best.2 < other.len as f64 - 0.5 {
                    out.push(Conflict { other: o, s_me: best.1 as f32, s_other: best.2 as f32, merge: false, w: OCC_HALF_W * 1.5, to, from, from_end, short, prio, prio_sig, same_rank });
                }
            }
        }
        let _ = net;
        let a = self.conf_flat.len();
        self.conf_flat.extend_from_slice(&out);
        (self.eh[c as usize].a, self.eh[c as usize].n) = (a as u32, out.len() as u16);
        a..a + out.len()
    }

    /// Veículo da conversão `cf.other` com a carroceria sobre a área do ponto de conflito que ainda não a terá
    /// liberado daqui a `t_arr` s (quando quem pergunta chegaria lá). Inclui quem já passou à faixa de saída com a
    /// traseira ainda na curva.
    ///
    /// `strict` (decisão antecipada, para o nó seguinte a uma faixa curta): quem segue para uma faixa de saída mais
    /// curta que ele não conta como "vai liberar a tempo" — parado nela, a traseira fica na área até ele passar pelo
    /// nó seguinte, e passar pode depender justamente de eu não entrar (ex.: retorno curto de mão dupla, cada um
    /// esperando na ponta da sua faixa com a traseira no caminho do outro). Conta também quem vai entrar na conversão
    /// concorrente rumo a essa faixa curta e já não consegue parar antes da linha.
    fn occ_by(&self, cf: &Conflict, t_arr: f32, me: usize, strict: bool) -> Option<usize> {
        let other = cf.other as usize;
        let (lo, hi) = (cf.s_other - cf.w, cf.s_other + cf.w);
        let to = cf.to as usize;
        let clear = |j: usize, rear: f32| !(strict && self.short_link(to, j)) && (hi - rear) / self.veh[j].v.max(0.05) > t_arr;
        // `occ` antes de cada lista: no caso comum (ninguém) só se leem os bits de ocupação
        for &j in self.vehs(other) {
            let j = j as usize;
            let (f, r) = (self.veh[j].s, self.veh[j].s - self.veh[j].vlen);
            if j != me && f >= lo && r <= hi && clear(j, r) {
                return Some(j);
            }
        }
        let olen = if self.occ(to) { self.eh[other].len } else { 0.0 };
        for &j in self.vehs(to).iter().take(3) {
            let j = j as usize;
            let r = olen + self.veh[j].s - self.veh[j].vlen;
            if r > hi {
                break;
            }
            if j != me && olen + self.veh[j].s >= lo && clear(j, r) {
                return Some(j);
            }
        }
        if strict {
            let fl = cf.from as usize;
            if let Some(&j) = self.vehs(fl).last() {
                let j = j as usize;
                let d = self.eh[fl].len - self.veh[j].s;
                if j != me && self.veh[j].choice == other as u32 && self.veh[j].enter_ok && !self.veh[j].ahead_held && self.short_link(to, j) && self.veh[j].v * self.veh[j].v / (2.0 * self.veh[j].bcomf) + 1.0 > d {
                    return Some(j);
                }
            }
        }
        None
    }

    /// Ponto de conflito à frente ocupado na conversão `cc`, para o veículo `i` cuja frente está em `s_on` na
    /// conversão (negativo = ainda na faixa, antes da linha): obstáculo parado antes da área (folga, 0, quem ocupa).
    fn occ_obstacle(&mut self, net: &Net, i: usize, cc: u32, s_on: f32) -> Option<(f32, f32, usize)> {
        // impasse dentro do cruzamento (ex.: quatro "fechando" uns aos outros), na curva ou num trecho mais curto que o
        // veículo entre dois nós (como `inside_stuck` em `may_enter`): segue mesmo assim, e mantém a decisão depois de
        // arrancar (`occ_go`) — menos diante de quem já está saindo do mesmo jeito, para sair um de cada vez
        let stuck = self.vex[i].occ_go == cc + 1 || self.veh[i].wait > OCC_DEADLOCK && {
            let e = self.veh[i].edge as usize;
            e >= self.nl || self.short_link(e, i)
        };
        self.occ_skipped = false;
        let r = self.conflicts_of(net, cc);
        let cfs = &self.conf_flat[r];
        let v = self.veh[i].v.max(1.0);
        let mut best: Option<(f32, f32, usize)> = None;
        for cf in cfs.iter() {
            if cf.merge {
                continue;
            }
            let stop = cf.s_me - cf.w - 0.5;
            if s_on > stop + 0.5 {
                continue; // já está na área: parar ali só pioraria
            }
            if best.map_or(false, |b| stop - s_on >= b.0) {
                continue;
            }
            let t_arr = (cf.s_me - cf.w - s_on).max(0.0) / v;
            if let Some(j) = self.occ_by(cf, t_arr, i, false) {
                if !stuck || self.occ_going(j) {
                    best = Some(((stop - s_on).max(0.0), 0.0, j));
                } else {
                    self.occ_skipped = true;
                }
                continue;
            }
            // outro veículo já na curva concorrente vai chegar à área antes de mim e ocupá-la enquanto eu passo:
            // freio se ainda dá (quem chega depois cede; empate pelo id). Última defesa contra a colisão quando a
            // brecha foi mal avaliada na linha.
            if s_on < 0.0 || stuck {
                continue;
            }
            let d_stop = stop - s_on;
            if d_stop < self.veh[i].v * self.veh[i].v / (2.0 * 7.0) {
                continue; // não dá mais para parar antes: segue (o outro é quem cede)
            }
            let t_clear_me = (cf.s_me + cf.w + self.veh[i].vlen - s_on) / v;
            let lo = cf.s_other - cf.w;
            for &j in self.vehs(cf.other as usize).iter() {
                let j = j as usize;
                if self.veh[j].s >= lo {
                    continue;
                }
                let t_j = (lo - self.veh[j].s) / self.veh[j].v.max(0.5);
                if t_j < t_clear_me && (t_j < t_arr || (t_j == t_arr && j < i)) {
                    best = Some((d_stop.max(0.0), 0.0, j));
                    break;
                }
            }
        }
        best
    }

    /// `j` já está saindo de um impasse por ocupação pela conversão em que está (ou que vai pegar)?
    fn occ_going(&self, j: usize) -> bool {
        let e = self.veh[j].edge as usize;
        let cj = if e >= self.nl { e as u32 } else { self.veh[j].choice };
        self.vex[j].occ_go != 0 && self.vex[j].occ_go - 1 == cj
    }

    /// Faixa `l` curta demais para o veículo `i` parar inteiro nela (só a de um nó a outro do mesmo cruzamento).
    fn short_link(&self, l: usize, i: usize) -> bool {
        // a moto usa o comprimento de um carro: o trecho do canteiro continua sendo parte do cruzamento para ela
        let vlen = if self.veh[i].kind == KIND_MOTO { 4.5 } else { self.veh[i].vlen };
        self.eh[l].len < vlen + 1.0
    }

    /// `o` tem preferência sobre `me`?
    fn has_priority(&self, me: &ConnRt, o: &ConnRt, signaled: bool) -> bool {
        if signaled {
            // fase verde: só a esquerda permissiva cede a quem segue em frente/direita
            return me.kind == K_LEFT && (o.kind == K_STRAIGHT || o.kind == K_RIGHT);
        }
        if o.rank != me.rank {
            return o.rank < me.rank;
        }
        if self.lanes[o.from as usize].seg == self.lanes[me.from as usize].seg {
            return false;
        }
        // mesma hierarquia: preferência a quem vem da direita (CTB art. 29)
        cross(me.u_me, o.u_me) < 0.0
    }

    /// Faixas curtas à frente (comuns no OSM, em cruzamentos de vários nós): quem vai ter de ceder num nó sem semáforo
    /// (ou ao fim de um trecho mais curto que o veículo, mesmo com semáforo) logo depois já decide daqui — senão só "vê" o cruzamento a poucos metros da linha, sem distância para parar.
    /// Devolve a distância até a linha onde terá de parar, ou ∞.
    fn ahead_stop_at(&mut self, net: &Net, i: usize, cc: u32, rest: f32) -> f32 {
        let d_check = (self.veh[i].v * self.veh[i].v / (2.0 * self.veh[i].bcomf) + 20.0).max(25.0);
        let (mut c, mut dist) = (cc, rest);
        // onde parar: na linha de uma faixa que comporte o veículo inteiro (senão a traseira fecha o nó anterior)
        let mut last_ok = rest;
        for _ in 0..3 {
            if self.eh[c as usize].fl & EF_TO_LONG != 0 {
                break; // faixa seguinte de 30 m ou mais
            }
            let f = self.eh[c as usize].to as usize;
            let flen = self.eh[f].len;
            let d2 = dist + self.eh[c as usize].len + flen;
            if flen >= 30.0 || d2 > d_check || self.occ(f) || self.occ(c as usize) {
                break;
            }
            let fits = flen >= self.veh[i].vlen + 1.0;
            let st = self.end_state[self.eh[f].from as usize];
            if st != 0 && !self.short_link(f, i) {
                // semáforo ao fim de uma faixa curta mais adiante: fechado (vermelho, ou amarelo com espaço para parar) já
                // segura daqui; aberto, o nó dele não é avaliado de longe
                let v = self.veh[i].v;
                if st == 1 || (st == 2 && v * v / (2.0 * self.veh[i].bcomf.max(AMBER_DECEL)) < d2 - 1.0) {
                    return if fits { d2 } else { last_ok };
                }
                break;
            }
            let c2 = self.stay_cost_of(i, self.drv(i), f).1;
            if c2 == NONE || c2 == SINK {
                break;
            }
            if !self.may_enter_from(net, i, c2, f, d2) {
                return if fits { d2 } else { last_ok };
            }
            if fits {
                last_ok = d2;
            }
            (c, dist) = (c2, d2);
        }
        f32::INFINITY
    }

    /// Pode entrar na conversão `cc` agora? (semáforo, preferência por brecha, espaço de saída)
    fn may_enter(&mut self, net: &Net, id: usize, cc: u32) -> bool {
        self.veh[id].held_box = false;
        let lane_id = self.veh[id].edge as usize;
        let d_end = self.eh[lane_id].len - self.veh[id].s;
        self.may_enter_from(net, id, cc, lane_id, d_end)
    }

    /// `may_enter` como se o veículo estivesse na faixa `lane_id`, a `d_end` do fim dela (também para o nó seguinte,
    /// ao fim de uma faixa curta à frente)
    fn may_enter_from(&mut self, net: &Net, id: usize, cc: u32, lane_id: usize, d_end: f32) -> bool {
        REASON.with(|r| r.set(0));
        BLOCKER.with(|b| b.set(-1));
        if cc == NONE {
            { REASON.with(|r| r.set(1)); return false; }
        }
        if cc == SINK {
            return true;
        }
        let end = self.eh[lane_id].from as usize;
        let st = self.end_state[end];
        let v = self.veh[id].v;
        let b = self.veh[id].bcomf;
        // trecho mais curto que o veículo entre dois nós (canteiro central estreito): quem está nele ainda está dentro do
        // cruzamento (a traseira fica no nó anterior) e termina a travessia sem esperar o semáforo do fim, cedendo a todos
        // — senão, parado ali, fecha o nó anterior e trava quem vem no sentido oposto
        let clearing = st != 0 && self.short_link(lane_id, id);
        let st = if clearing { 0 } else { st };
        let signaled = st != 0;
        // quem decidiu seguir no amarelo (sem distância para parar) mantém a decisão no começo do vermelho (vermelho geral)
        let committed = st == 1 && self.vex[id].amber_go == lane_id as u32 + 1 && self.red_age[end] + d_end.max(0.0) / v.max(1.0) < AMBER_COMMIT;
        // parcela de motos que avança o vermelho (fase 9): parada na linha há `MOTO_RED_WAIT` s, avalia o nó como se
        // não tivesse preferência sobre ninguém, com brecha folgada; depois de arrancar mantém a decisão (`MB_REDGO`)
        let red_go = st == 1 && !committed && !clearing && self.veh[id].moto_beh & MB_RED != 0 && lane_id == self.veh[id].edge as usize
            && (self.veh[id].moto_beh & MB_REDGO != 0 || (d_end < 5.0 && v < 0.5 && self.veh[id].wait >= MOTO_RED_WAIT));
        if st == 1 && !committed && !red_go {
            { REASON.with(|r| r.set(2)); return false; }
        }
        if st == 2 {
            // dá para parar freando a até 3 m/s² (taxa usual do MBST vol. V para o amarelo)?
            if v * v / (2.0 * b.max(AMBER_DECEL)) < d_end - 1.0 {
                { REASON.with(|r| r.set(3)); return false; }
            }
            if lane_id == self.veh[id].edge as usize {
                self.vex[id].amber_go = lane_id as u32 + 1;
            }
        }
        // placa "Pare": para na linha por ~1,5 s antes de avaliar a brecha
        if !signaled && self.eh[lane_id].fl & EF_STOP != 0 && self.vex[id].stop_ok != lane_id as u32 + 1 {
            if v < 0.3 && d_end < 5.0 && self.veh[id].wait >= 1.5 {
                self.vex[id].stop_ok = lane_id as u32 + 1;
            } else {
                REASON.with(|r| r.set(10));
                return false;
            }
        }
        let (me_idx, to_lane) = (cc as usize - self.nl, self.eh[cc as usize].to);
        // fila justa na saída: quem espera há mais tempo, vindo de outra faixa para a mesma faixa de saída, passa antes
        // (sem outra conversão rumo à mesma saída não há com quem comparar)
        if self.eh[cc as usize].fl & EF_RIVAL != 0 || self.eh[cc as usize].from as usize != lane_id {
            let node = self.eh[cc as usize].node;
            let my_wait = self.veh[id].wait;
            // as conversões que chegam a `to_lane` (mesma ordem de `node_conns[node]`, filtrada por `to`)
            let (lo, hi) = (self.lin_off[to_lane as usize] as usize, self.lin_off[to_lane as usize + 1] as usize);
            let my_rank = self.conns[me_idx].rank;
            for oc in &self.lin[lo..hi] {
                let o = oc.c;
                if oc.node != node || oc.from as usize == lane_id {
                    continue;
                }
                if self.end_state[oc.from_end as usize] == 1 {
                    continue;
                }
                // a ordem de espera só desempata entre iguais: quem tem preferência (o anel da rotatória sobre quem
                // entra, a via principal sobre a secundária) não cede a vez a quem não tem
                if !signaled && my_rank < oc.rank {
                    continue;
                }
                if !self.occ(oc.from as usize) {
                    continue;
                }
                if let Some(&j) = self.eh[oc.from as usize].list.last() {
                    let j = j as usize;
                    // só cede a quem vai mesmo entrar: liberado no nó (`enter_ok`) e não retido por um nó logo adiante —
                    // senão dois que se cedem a vez (direto ou em roda) ficam parados para sempre
                    if self.veh[j].choice == o && self.veh[j].v < 0.5 && self.veh[j].enter_ok && !self.veh[j].ahead_held && (self.veh[j].wait > my_wait + 2.0 || (self.veh[j].wait >= my_wait - 2.0 && j < id)) {
                        REASON.with(|r| r.set(9));
                        BLOCKER.with(|b| b.set(j as i64));
                        return false;
                    }
                }
            }
        }
        // espaço de saída (keep-clear): fim da faixa de destino e entrada da conversão
        // impasse prolongado (anel/entroncamento travado): aceita "bloquear o cruzamento", reduzindo a folga exigida
        let need = (self.veh[id].vlen + 2.0) * (1.0 - ((self.veh[id].wait - 30.0) / 50.0).clamp(0.0, 1.0)).max(0.1);
        // quem "fecha o cruzamento" entra com qualquer brecha na saída e, se a fila parar, fica parado na curva
        let need = if self.vex[id].box_blocker { need.min(1.0) } else { need };
        // quem já está andando na faixa de saída vai estar mais à frente quando eu chegar lá
        let t_enter = (d_end + self.eh[cc as usize].len) / v.max(3.0);
        if let Some(&j) = self.vehs(to_lane as usize).first() {
            let j = j as usize;
            let moving = if self.veh[j].v > 1.5 { self.veh[j].v.min(8.0) * 0.6 * t_enter } else { 0.0 };
            if self.veh[j].s - self.veh[j].vlen + moving < need {
                { REASON.with(|r| r.set(4)); BLOCKER.with(|b| b.set(j as i64)); return false; }
            }
        }
        if let Some(&j) = self.eh[cc as usize].list.first() {
            let j = j as usize;
            // ainda no começo da curva e quase parado (fila); andando, é só o líder de quem vem atrás (IDM)
            if self.veh[j].s - self.veh[j].vlen < 2.0 && self.veh[j].v < 3.0 {
                { REASON.with(|r| r.set(5)); BLOCKER.with(|b| b.set(j as i64)); return false; }
            }
        }
        // contramão (fase 9): a moto só entra com a faixa real do lado vazia e ninguém entrando nela; quem vai entrar
        // nessa faixa espera a moto sair da contramão
        if self.eh[to_lane as usize].fl & EF_CONTRA != 0 && !self.contra_clear(to_lane as usize) {
            REASON.with(|r| r.set(12));
            return false;
        }
        if self.eh[to_lane as usize].fl & EF_BY != 0 && self.contra_busy(to_lane as usize) {
            REASON.with(|r| r.set(13));
            return false;
        }
        let relaxed = self.veh[id].wait > 10.0;
        let r = self.conflicts_of(net, cc);
        let conflicts = &self.conf_flat[r];
        // ponto de conflito ocupado por quem está dentro do cruzamento (inclusive parado, "fechando" o cruzamento):
        // ninguém entra, com qualquer sinal ou preferência — exceto quem já está dentro dele, num trecho mais curto que
        // o veículo, parado há muito tempo (impasse, como em `occ_obstacle`)
        let inside_stuck = lane_id == self.veh[id].edge as usize && self.short_link(lane_id, id) && (self.veh[id].wait > OCC_DEADLOCK || self.vex[id].occ_go == cc + 1);
        // avaliando de longe o nó seguinte a uma faixa curta (`ahead_stop_at`): ocupação sem crédito de "vai liberar"
        let ahead = lane_id != self.veh[id].edge as usize;
        if !inside_stuck {
            let a = (self.veh[id].amax * 0.6).max(0.5);
            for cf in conflicts.iter() {
                if cf.merge {
                    continue;
                }
                // ninguém na outra conversão nem na saída dela (e, de longe, nem na chegada): nada a verificar
                if !self.occ(cf.other as usize) && !self.occ(cf.to as usize) && !(ahead && self.occ(cf.from as usize)) {
                    continue;
                }
                let dist = (d_end + cf.s_me - cf.w).max(0.0);
                let t_arr = (-v + (v * v + 2.0 * a * dist).sqrt()) / a;
                if let Some(j) = self.occ_by(cf, t_arr, id, ahead) {
                    if lane_id == self.veh[id].edge as usize {
                        self.veh[id].held_box = true;
                    }
                    REASON.with(|r| r.set(11));
                    BLOCKER.with(|b| b.set(j as i64));
                    return false;
                }
                // quem já está na curva concorrente (andando) e chega à área antes de eu sair dela, mesmo sem ter
                // preferência (ex.: duas esquerdas opostas no mesmo verde): não entro na frente dele
                let lo = cf.s_other - cf.w;
                let t_clear = t_arr + (2.0 * cf.w + self.veh[id].vlen) / v.max(2.0);
                for &j in self.vehs(cf.other as usize).iter() {
                    let j = j as usize;
                    if self.veh[j].s >= lo || self.veh[j].v < 0.5 {
                        continue;
                    }
                    let t_j = (lo - self.veh[j].s) / self.veh[j].v;
                    if t_j < t_clear && t_j <= t_arr + 1.0 {
                        REASON.with(|r| r.set(7));
                        BLOCKER.with(|b| b.set(j as i64));
                        return false;
                    }
                }
            }
        }
        // saída da contramão parada há muito tempo: segue (quem ela segura não anda até ela sair)
        if self.eh[lane_id].fl & EF_CONTRA != 0 && self.veh[id].wait > OCC_DEADLOCK {
            return true;
        }
        let t_gap = if red_go { MOTO_RED_GAP } else if relaxed { 1.0 } else { 2.2 };
        let v_me = v.max(2.0);
        // tempo para percorrer `dist` partindo da velocidade atual e acelerando (parado, não se cruza a 2 m/s constantes)
        let a_me = (self.veh[id].amax * 0.6).max(0.5);
        let t_reach = |dist: f32| (-v + (v * v + 2.0 * a_me * dist.max(0.0)).sqrt()) / a_me;
        // paciência: quem espera muito só cede a quem realmente chega logo
        let patient = self.veh[id].wait > 30.0 && !red_go;
        for &cf in conflicts.iter() {
            let fl = cf.from as usize;
            // ninguém na outra conversão nem na faixa que a alimenta, nem faixa curta (olha quem vem antes dela)
            let other_on = self.occ(cf.other as usize);
            if !other_on && !self.occ(fl) && !cf.short {
                continue;
            }
            // fusão sem placa nem semáforo e de mesma hierarquia: zíper (quem chega primeiro entra), sem prioridade fixa à direita
            let zip = cf.merge && !signaled && cf.same_rank;
            if !clearing && !red_go && (zip || !(if signaled { cf.prio_sig } else { cf.prio })) {
                // fusão sem semáforo em que eu tenho a preferência: não paro na linha por quem vem da via secundária
                // (ele é que cede); quem já está na conversão dele e chega antes ao ponto vira meu líder (`merge_ghost`)
                if cf.merge && !signaled && !zip {
                    continue;
                }
                // convergência na mesma faixa sem preferência (zíper): em movimento, entra quem chega primeiro ao ponto,
                // com uma folga; quem já está parado esperando entra quando o próximo da outra corrente ainda consegue
                // frear com conforto — esse cede (senão, num fluxo contínuo, quem espera nunca entraria)
                if cf.merge {
                    let t_me = t_reach(d_end + cf.s_me).min((d_end + cf.s_me) / v_me);
                    let queued = self.veh[id].wait > MERGE_WAIT;
                    let blocked = self.vehs(cf.other as usize).iter().find(|&&j| {
                        let j = j as usize;
                        if self.veh[j].s - self.veh[j].vlen > cf.s_other + 1.0 {
                            return false; // já passou do ponto
                        }
                        // quem saiu parado da linha agora há pouco acelera como eu (a 2 m/s constantes parecia longe)
                        let (vj, aj) = (self.veh[j].v, (self.veh[j].amax * 0.6).max(0.5));
                        let t_j = (-vj + (vj * vj + 2.0 * aj * (cf.s_other - self.veh[j].s).max(0.0)).sqrt()) / aj;
                        t_j < t_me + MERGE_GAP || (t_j == t_me && cf.other < cc)
                    }).or_else(|| self.vehs(fl).iter().rev().take(2).find(|&&j| {
                        let j = j as usize;
                        if self.veh[j].v < 0.5 {
                            return false; // parado na linha: a ordem de espera (acima) arbitra
                        }
                        let d_j = self.eh[fl].len - self.veh[j].s;
                        let can_stop = self.veh[j].v * self.veh[j].v / (2.0 * self.veh[j].bcomf) + 3.0 < d_j;
                        // cede a quem espera: em fila (corrente lenta) alterna um a um; em fluxo livre só depois de muita espera
                        if can_stop && ((queued && self.veh[j].v < MERGE_SLOW) || self.veh[id].wait > MERGE_COURTESY) {
                            return false;
                        }
                        let t_j = (d_j + cf.s_other) / self.veh[j].v.max(2.0);
                        t_j < t_me + MERGE_GAP || (t_j == t_me && cf.other < cc)
                    })).copied();
                    if let Some(j) = blocked {
                        { REASON.with(|r| r.set(6)); BLOCKER.with(|b| b.set(j as i64)); return false; }
                    }
                    // eu ainda posso frear e alguém da outra corrente está parado esperando há mais tempo: cedo a vez
                    if self.veh[id].v * self.veh[id].v / (2.0 * self.veh[id].bcomf) + 3.0 < d_end {
                        let slow = self.veh[id].v < MERGE_SLOW;
                        if let Some(&k) = self.vehs(fl).last() {
                            let k = k as usize;
                            // como na fila justa: quem tem preferência (anel, via principal) não cede, e ninguém cede a
                            // quem está retido por um nó logo adiante (não vai entrar)
                            let yields = signaled || self.conns[me_idx].rank >= self.conns[cf.other as usize - self.nl].rank;
                            if yields && !self.veh[k].ahead_held && self.veh[k].choice == cf.other && self.veh[k].v < 0.5 && self.veh[k].wait > self.veh[id].wait && ((slow && self.veh[k].wait > MERGE_WAIT) || self.veh[k].wait > MERGE_COURTESY) {
                                { REASON.with(|r| r.set(6)); BLOCKER.with(|b| b.set(k as i64)); return false; }
                            }
                        }
                    }
                }
                continue;
            }
            // aproximação concorrente com sinal vermelho não disputa a brecha (só quem já está na conversão) — pelo sinal
            // dela, não o meu: quem atravessa um trecho curto entre dois nós avalia o segundo sem semáforo (`clearing`)
            let red = self.end_state[cf.from_end as usize] == 1;
            if red && !other_on {
                continue;
            }
            // chegada minha ao ponto de conflito
            let t_me = t_reach(d_end + cf.s_me).min((d_end + cf.s_me) / v_me);
            // fusão cedendo à preferencial (alça, rua que desemboca numa avenida): não é cruzamento. Quem entra acelera de
            // verdade pela conversão e só precisa que, quando chegar ao ponto, o seguidor da preferencial esteja longe o
            // bastante para o IDM dele não pedir mais que `MERGE_BRAKE` (como o `b_safe` do MOBIL); quem passa antes,
            // com folga, fica à frente
            let ins = if cf.merge && !red_go { Some(self.merge_arrival(id, cc, d_end + cf.s_me)) } else { None };
            let vlen_me = self.veh[id].vlen;
            let blocks = |t_j: f32, j: usize| -> bool {
                let Some((t_m, v_m)) = ins else { return !(t_me + t_gap < t_j) };
                let vj = self.veh[j].v.max(2.0);
                if t_j + (self.veh[j].vlen + 2.0) / vj + 1.0 < t_m {
                    return false;
                }
                let gap = vj * (t_j - t_m) - vlen_me;
                if gap <= 0.5 {
                    return true;
                }
                let (aj, bj) = (self.veh[j].amax, self.veh[j].bcomf);
                let s_star = 2.0 + (vj * self.veh[j].tgap + vj * (vj - v_m) / (2.0 * (aj * bj).sqrt())).max(0.0);
                let free = 1.0 - (vj / self.desired_speed(j).max(0.5)).powi(4);
                let need = if relaxed { MERGE_BRAKE * 1.25 } else { MERGE_BRAKE };
                aj * (free - (s_star / gap).powi(2)) < -need
            };
            // veículos já na conversão concorrente
            for &j in self.vehs(cf.other as usize).iter() {
                let j = j as usize;
                let (sj, lj) = (self.veh[j].s, self.veh[j].vlen);
                if sj - lj > cf.s_other + 1.5 {
                    continue; // já liberou o ponto
                }
                let t_j = if sj >= cf.s_other { 0.0 } else { (cf.s_other - sj) / self.veh[j].v.max(2.0) };
                if blocks(t_j, j) {
                    { REASON.with(|r| r.set(7)); BLOCKER.with(|b| b.set(j as i64)); return false; }
                }
            }
            // os que estão chegando pela faixa que alimenta a conversão
            if red {
                continue;
            }
            for &j in self.vehs(fl).iter().rev().take(2) {
                let j = j as usize;
                // desempate anti-impasse (ex.: quatro aproximações cedendo à direita): quem espera há mais tempo passa
                if !signaled && self.veh[j].v < 0.5 && self.veh[j].wait + 3.0 < self.veh[id].wait {
                    continue;
                }
                // parado na linha e sem poder entrar (fila, saída cheia, nó logo adiante): não vai ocupar o cruzamento agora
                if self.veh[j].v < 0.5 && (!self.veh[j].enter_ok || self.veh[j].ahead_held) {
                    continue;
                }
                // quem está parado na linha há tempo está bloqueado (não vai ocupar o cruzamento já): não prende quem espera muito
                if !red_go && self.veh[j].v < 0.5 && self.veh[j].wait > 3.0 && self.veh[id].wait > 6.0 {
                    continue;
                }
                let d_j = self.eh[fl].len - self.veh[j].s;
                let t_j = (d_j + cf.s_other) / self.veh[j].v.max(2.0);
                if patient && t_j > 4.0 {
                    continue;
                }
                if blocks(t_j, j) {
                    { REASON.with(|r| r.set(8)); BLOCKER.with(|b| b.set(j as i64)); return false; }
                }
            }
            // faixa concorrente curta (comum no OSM: cruzamentos de vários nós): quem vem rápido antes dela, na conversão
            // ou na faixa anterior rumo a ela, chega ao ponto de conflito em poucos segundos sem estar à vista
            if cf.short && !patient {
                let fl_len = self.eh[fl].len;
                let horizon = ins.map_or(t_me + t_gap, |(t_m, _)| t_m + 3.0);
                if let Some(j) = self.fast_before(fl, fl_len + cf.s_other, horizon) {
                    { REASON.with(|r| r.set(8)); BLOCKER.with(|b| b.set(j as i64)); return false; }
                }
            }
        }
        if red_go {
            self.veh[id].moto_beh |= MB_REDGO;
        }
        true
    }

    /// Chegada de `id` ao ponto de fusão a `dist` m, acelerando firme (0,8 × a máx.) até a velocidade da conversão
    /// `cc`: (tempo, velocidade ao chegar).
    fn merge_arrival(&self, id: usize, cc: u32, dist: f32) -> (f32, f32) {
        let v = self.veh[id].v;
        let a = (self.veh[id].amax * 0.8).max(0.5);
        let vc = self.eh[cc as usize].vmax.max(v).max(1.0);
        let dist = dist.max(0.0);
        let d_acc = (vc * vc - v * v) / (2.0 * a);
        if dist <= d_acc {
            let vm = (v * v + 2.0 * a * dist).sqrt();
            ((vm - v) / a, vm)
        } else {
            ((vc - v) / a + (dist - d_acc) / vc, vc)
        }
    }

    /// Veículo rápido (≥ `FAST_BEFORE` m/s) que vai entrar na faixa `fl` vindo de uma conversão que chega a ela (já na
    /// conversão ou na faixa anterior, com essa conversão escolhida e liberado) e percorre `extra` metros a partir do
    /// início de `fl` em menos de `t_max` s.
    fn fast_before(&self, fl: usize, extra: f32, t_max: f32) -> Option<usize> {
        for le in &self.lin[self.lin_off[fl] as usize..self.lin_off[fl + 1] as usize] {
            let p = le.c;
            let pl = le.from as usize;
            if !self.occ(p as usize) && !self.occ(pl) {
                continue;
            }
            let plen = self.eh[p as usize].len;
            for &j in self.eh[p as usize].list.iter() {
                let j = j as usize;
                if self.veh[j].v >= FAST_BEFORE && (plen - self.veh[j].s + extra) / self.veh[j].v < t_max {
                    return Some(j);
                }
            }
            // aproximação anterior fechada: quem está nela vai parar
            if self.end_state[le.from_end as usize] == 1 {
                continue;
            }
            if let Some(&j) = self.eh[pl].list.last() {
                let j = j as usize;
                if self.veh[j].choice == p && self.veh[j].enter_ok && self.veh[j].v >= FAST_BEFORE && (self.eh[pl].len - self.veh[j].s + plen + extra) / self.veh[j].v < t_max {
                    return Some(j);
                }
            }
        }
        None
    }

    // ---- passo

    /// Líder (folga até a traseira dele, velocidade) para o veículo `i`, ou None.
    fn leader(&mut self, net: &Net, i: usize, e: usize, k: usize, front_decides: bool) -> Option<(f32, f32)> {
        let list = &self.eh[e].list;
        if k + 1 < list.len() {
            let j = list[k + 1] as usize;
            return Some((self.veh[j].s - self.veh[j].vlen - self.veh[i].s, self.veh[j].v));
        }
        if e < self.nl {
            return self.lane_end_lead(net, i, e, front_decides);
        }
        self.conn_lead(net, i, e)
    }

    /// Líder virtual de quem é o primeiro da faixa `e` (ou a primeira moto do corredor, com `e` = faixa de referência):
    /// retenção na linha, conversão escolhida, fusão e faixa de destino curta com semáforo fechado.
    fn lane_end_lead(&mut self, net: &Net, i: usize, e: usize, front_decides: bool) -> Option<(f32, f32)> {
        let elen = self.eh[e].len;
        let rest = elen - self.veh[i].s;
        {
            let cc = self.veh[i].choice;
            if cc == SINK {
                return None; // sai da rede ao fim da faixa; sem líder virtual
            }
            if front_decides {
                self.veh[i].ahead_held = false;
            }
            // linha de retenção virtual quando não pode entrar
            if rest < LOOKAHEAD && front_decides {
                let d_check = (self.veh[i].v * self.veh[i].v / (2.0 * self.veh[i].bcomf) + 20.0).max(25.0);
                if rest <= d_check {
                    if (self.tick + i as u64) & 1 == 0 || self.veh[i].wait > 0.0 && false {
                        self.veh[i].enter_ok = self.may_enter(net, i, cc);
                    }
                    if !self.veh[i].enter_ok {
                        return Some((rest.max(0.0), 0.0));
                    }
                } else {
                    self.veh[i].enter_ok = false;
                }
            }
            if cc == NONE {
                return Some((rest.max(0.0), 0.0));
            }
            // faixa seguinte curta terminando em nó sem semáforo: quem vai ter de ceder lá já decide daqui (senão só
            // "vê" o cruzamento a poucos metros da linha, sem distância para parar)
            let ahead = if front_decides && cc != SINK { Some((self.ahead_stop_at(net, i, cc, rest), 0.0)).filter(|a| a.0.is_finite()) } else { None };
            // parar na própria linha (e não mais adiante, ao fim de uma faixa curta que o comporte) = não vai entrar agora
            if front_decides {
                self.veh[i].ahead_held = ahead.map_or(false, |a| a.0 <= rest + 0.5);
            }
            // dentro da conversão escolhida
            let to = self.eh[cc as usize].to;
            let clen = self.eh[cc as usize].len;
            let other = if self.occ(cc as usize) {
                let j = self.eh[cc as usize].list[0] as usize;
                Some((rest + self.veh[j].s - self.veh[j].vlen, self.veh[j].v))
            } else if let Some(&j) = self.vehs(to as usize).first() {
                let j = j as usize;
                Some((rest + clen + self.veh[j].s - self.veh[j].vlen, self.veh[j].v))
            } else {
                None
            };
            let other = if rest < LOOKAHEAD { min_lead(other, self.merge_ghost(net, i, cc, rest)) } else { other };
            // faixa de destino curta que termina em semáforo fechado: a retenção dela também vale para quem ainda está antes
            if self.eh[cc as usize].fl & EF_TO_LONG == 0 && !self.short_link(to as usize, i) {
                let tl = &self.eh[to as usize];
                let st = self.end_state[tl.from as usize];
                if st == 1 || (st == 2 && self.veh[i].v * self.veh[i].v / (2.0 * self.veh[i].bcomf.max(AMBER_DECEL)) < rest + clen + tl.len - 1.0) {
                    let stop = (rest + clen + tl.len - 0.5, 0.0);
                    return Some(match other {
                        Some(o) if o.0 < stop.0 => o,
                        _ => stop,
                    });
                }
            }
            match (other, ahead) {
                (Some(o), Some(a)) if a.0 < o.0 => Some(a),
                (None, a) => a,
                (o, _) => o,
            }
        }
    }

    /// Líder de quem está à frente na conversão `e`.
    fn conn_lead(&mut self, net: &Net, i: usize, e: usize) -> Option<(f32, f32)> {
        let rest = self.eh[e].len - self.veh[i].s;
        {
            let to = self.eh[e].to;
            let other = self.vehs(to as usize).first().map(|&j| {
                let j = j as usize;
                (rest + self.veh[j].s - self.veh[j].vlen, self.veh[j].v)
            });
            let other = min_lead(other, self.merge_ghost(net, i, e as u32, -self.veh[i].s));
            let other = if self.corr_beside(to as usize) { min_lead(other, self.corr_lane_intruder(to as usize, i, -rest)) } else { other };
            // já dentro da conversão: a retenção da faixa de destino curta com semáforo fechado continua valendo
            // (senão quem freou antes da conversão volta a acelerar nela e chega à faixa curta sem espaço para parar)
            if self.eh[e].fl & EF_TO_LONG == 0 && !self.short_link(to as usize, i) {
                let tl = &self.eh[to as usize];
                let st = self.end_state[tl.from as usize];
                if st == 1 || (st == 2 && self.veh[i].v * self.veh[i].v / (2.0 * self.veh[i].bcomf.max(AMBER_DECEL)) < rest + tl.len - 1.0) {
                    let stop = (rest + tl.len - 0.5, 0.0);
                    return Some(match other {
                        Some(o) if o.0 < stop.0 => o,
                        _ => stop,
                    });
                }
            }
            other
        }
    }

    /// Líder projetado numa fusão: quem está numa conversão que converge com a minha (`cc`, cuja linha está a `d0` m da
    /// minha frente; negativo = já estou nela) e chega antes ao ponto de fusão é seguido como se já estivesse à frente,
    /// a (minha distância ao ponto − a dele − o comprimento dele). Antes ele só virava líder ao chegar à faixa de saída.
    fn merge_ghost(&mut self, _net: &Net, i: usize, cc: u32, d0: f32) -> Option<(f32, f32)> {
        // as fusões de `conflicts_of(cc)`, na mesma ordem: conversões do mesmo nó para a mesma faixa de saída, vindas
        // de outra faixa (a lista achatada `lin` evita varrer todos os conflitos e tocar nas `ConnRt`)
        let me = &self.eh[cc as usize];
        if me.fl & EF_RIVAL == 0 {
            return None;
        }
        let (to, node, from) = (me.to as usize, me.node, me.from);
        let d_me = d0 + self.eh[cc as usize].len;
        let mut best: Option<(f32, f32)> = None;
        for le in &self.lin[self.lin_off[to] as usize..self.lin_off[to + 1] as usize] {
            let o = le.c;
            if o == cc || le.node != node || le.from == from || !self.occ(o as usize) {
                continue;
            }
            let s_other = self.eh[o as usize].len;
            for &j in self.eh[o as usize].list.iter() {
                let j = j as usize;
                let dj = s_other - self.veh[j].s;
                if j == i || dj >= d_me {
                    continue;
                }
                let gap = d_me - dj - self.veh[j].vlen;
                // ainda antes da linha, lado a lado com ele na projeção: quem decide é a entrada (`may_enter`), não o líder
                if d0 > 0.0 && gap < 1.0 {
                    continue;
                }
                // ele (mais rápido) libera o ponto antes de eu chegar: vai estar à frente e se afastando, não freio já
                if self.veh[j].v > self.veh[i].v && (dj + self.veh[j].vlen) / self.veh[j].v.max(0.5) + 0.5 < d_me / self.veh[i].v.max(2.0) {
                    continue;
                }
                best = min_lead(best, Some((gap, self.veh[j].v)));
            }
        }
        best
    }

    fn desired_speed(&self, i: usize) -> f32 {
        let e = &self.eh[self.veh[i].edge as usize];
        if (self.veh[i].edge as usize) < self.nl {
            e.vmax * self.veh[i].vfac
        } else {
            (e.vfrom * self.veh[i].vfac).min(e.vmax)
        }
    }

    // Leitura antecipada: antes de cada bloco de `TOUCH` arestas/veículos, lê um campo de cada registro que o bloco vai
    // usar. As leituras são independentes, então o processador busca várias linhas de cache ao mesmo tempo, em vez de
    // esperar uma falta por vez no meio do cálculo (o WASM não tem instrução de prefetch). Não altera nenhum estado.

    /// Bloco de arestas ocupadas a partir de `active[ai]`: a lista, os veículos dela e, para o primeiro da fila, a
    /// conversão escolhida, os conflitos dela e quem está à frente.
    fn touch_edges(&self, ai: usize) {
        let block = &self.active[ai..(ai + TOUCH).min(self.active.len())];
        let mut x = 0u32;
        for &e in block {
            x ^= self.eh[e as usize].node;
        }
        std::hint::black_box(x);
        for &e in block {
            for &j in self.eh[e as usize].list.iter() {
                x ^= self.veh[j as usize].edge;
            }
        }
        std::hint::black_box(x);
        // conversão (ou faixa) seguinte de quem está na frente
        let next = |e: u32| -> Option<usize> {
            if e as usize >= self.nl {
                return Some(e as usize);
            }
            let c = self.veh[*self.eh[e as usize].list.last()? as usize].choice;
            (c < SINK).then_some(c as usize)
        };
        for &e in block {
            if let Some(c) = next(e) {
                x ^= self.eh[c].node;
            }
            if let Some(&j) = self.eh[e as usize].list.last() {
                x ^= self.vex[j as usize].tgt;
            }
        }
        std::hint::black_box(x);
        for &e in block {
            if let Some(c) = next(e) {
                let h = &self.eh[c];
                let lo = self.lin_off[h.to as usize] as usize;
                if h.fl & EF_RIVAL != 0 {
                    x ^= self.lin[lo].c;
                }
                if self.occ(h.to as usize) {
                    x ^= self.eh[h.to as usize].node;
                }
                // uma linha de cache a cada dois conflitos
                if h.a != u32::MAX {
                    for k in (0..h.n as usize).step_by(2) {
                        x ^= self.conf_flat[h.a as usize + k].other;
                    }
                }
            }
        }
        std::hint::black_box(x);
        for &e in block {
            if let Some(c) = next(e) {
                if let Some(&j) = self.vehs(self.eh[c].to as usize).first() {
                    x ^= self.veh[j as usize].edge;
                }
            }
        }
        std::hint::black_box(x);
    }

    /// Bloco de veículos da integração: aresta de cada um e acumuladores do trecho dela.
    fn touch_metrics(&self, i: usize) {
        let hi = (i + TOUCH).min(self.veh.len());
        let mut x = 0u32;
        for v in &self.veh[i..hi] {
            x ^= self.eh[v.edge as usize].node;
        }
        std::hint::black_box(x);
        for v in &self.veh[i..hi] {
            if (v.edge as usize) < self.nl {
                x ^= self.metrics.touch(self.eh[v.edge as usize].node as usize);
            }
        }
        std::hint::black_box(x);
    }

    /// Bloco de arestas com 2+ veículos (`enforce_gaps`).
    fn touch_multi(&self, mi: usize) {
        let block = &self.multi[mi..(mi + TOUCH).min(self.multi.len())];
        let mut x = 0u32;
        for &e in block {
            x ^= self.eh[e as usize].node;
        }
        std::hint::black_box(x);
        for &e in block {
            for &j in self.eh[e as usize].list.iter() {
                x ^= self.veh[j as usize].edge;
            }
        }
        std::hint::black_box(x);
    }

    /// Bloco de veículos da troca de faixa: só os que vão avaliar neste passo.
    fn touch_lane_change(&self, i: usize) {
        let hi = (i + TOUCH).min(self.veh.len());
        let mut x = 0u32;
        for k in i..hi {
            let v = &self.veh[k];
            if v.cool <= 0.0 && (v.edge as usize) < self.nl {
                x ^= self.eh[v.edge as usize].node ^ self.vex[k].tgt ^ self.sc_memo[k][v.edge as usize & (SC_MEMO_N - 1)].get().l;
            }
        }
        std::hint::black_box(x);
    }

    pub fn step(&mut self, net: &Net) {
        #[cfg(not(target_arch = "wasm32"))]
        let mut _t = std::time::Instant::now();
        macro_rules! lap {
            ($k:expr) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.prof[$k] += _t.elapsed().as_secs_f64() * 1e3;
                    _t = std::time::Instant::now();
                }
            };
        }
        if self.init_missing() > 0 {
            self.init_fill(net);
        }
        let dt = self.dt;
        if self.time >= self.next_matrix_at {
            self.refresh_matrix(net);
        }
        self.update_signals(net);
        self.route_step();
        lap!(0);
        self.spawn(net);
        lap!(1);

        // pedidos de passagem: quem está com seta ligada para uma troca obrigatória
        for &(l, _) in &self.wants {
            self.want_lane[l as usize] = false;
        }
        self.wants.clear();
        for i in 0..self.alive.len() {
            // seta ligada há muito sem nova tentativa (a cada tentativa ela é renovada) não é mais pedido
            if self.alive[i] && self.veh[i].mand && self.vex[i].blink_to != NONE && (self.veh[i].edge as usize) < self.nl && (self.time as f32 - self.vex[i].blink_t) < 10.0 {
                self.wants.push((self.vex[i].blink_to, i as u32));
            }
        }
        self.wants.sort_unstable();
        for &(l, _) in &self.wants {
            self.want_lane[l as usize] = true;
        }
        // 1) acelerações (com o estado do início do passo), percorrendo as arestas ocupadas em ordem crescente
        let n = self.alive.len();
        self.multi.clear();
        self.active.clear();
        for (w, &bits) in self.occ_bits.iter().enumerate() {
            let mut b = bits;
            while b != 0 {
                self.active.push((w * 64) as u32 + b.trailing_zeros());
                b &= b - 1;
            }
        }
        for ai in 0..self.active.len() {
            if ai % TOUCH == 0 {
                self.touch_edges(ai);
            }
            let e = self.active[ai] as usize;
            let len = self.eh[e].list.len();
            if len == 0 {
                continue;
            }
            if len >= 2 {
                self.multi.push(e as u32);
            }
            for k in 0..len {
                let i = self.eh[e].list[k] as usize;
                let front = k + 1 == len;
                let mut lead = self.leader(net, i, e, k, front);
                // dentro do cruzamento (ou chegando à linha já liberado): para antes de um ponto de conflito ocupado
                let occ = if e >= self.nl {
                    self.veh[i].held_box = false;
                    let o = self.occ_obstacle(net, i, e as u32, self.veh[i].s);
                    if o.is_none() && self.occ_skipped {
                        self.vex[i].occ_go = e as u32 + 1;
                    }
                    o
                } else if front && self.veh[i].enter_ok && self.veh[i].choice != NONE && self.veh[i].choice != SINK && self.eh[e].len - self.veh[i].s < 40.0 {
                    let rest = self.eh[e].len - self.veh[i].s;
                    let o = self.occ_obstacle(net, i, self.veh[i].choice, -rest);
                    if o.is_none() && self.occ_skipped {
                        self.vex[i].occ_go = self.veh[i].choice + 1;
                    }
                    o
                } else {
                    None
                };
                if let Some(o) = occ.map(|o| (o.0, o.1)) {
                    self.veh[i].held_box = true;
                    if lead.map_or(true, |l| o.0 < l.0) {
                        lead = Some(o);
                    }
                }
                // moto entrando no corredor ao lado, ainda com a carroceria nesta faixa
                if e < self.nl && self.corr_beside(e) {
                    lead = min_lead(lead, self.corr_lane_intruder(e, i, self.veh[i].s));
                }
                if e < self.nl && self.want_lane[e] {
                    if let Some(c) = self.courtesy(i, e, k) {
                        if lead.map_or(true, |l| c.0 < l.0) {
                            lead = Some((c.0, c.1));
                        }
                    }
                }
                // parada no ponto (ônibus de linha, ou carro da parcela que para no ponto)
                if e < self.nl && (self.veh[i].route != NONE || self.veh[i].stop_car == 1) {
                    if let Some(o) = self.stop_lead(i, e) {
                        lead = min_lead(lead, Some(o));
                    }
                }
                let v = self.veh[i].v;
                let v0 = self.desired_speed(i).max(0.5);
                let (a_max, b, t) = (self.veh[i].amax, self.veh[i].bcomf, self.veh[i].tgap);
                let free = 1.0 - (v / v0).powi(4);
                let mut interact = 0.0;
                if let Some((gap, vl)) = lead {
                    let gap = gap.max(0.1);
                    let s0 = self.s0_of(i);
            let s_star = s0 + (v * t + v * (v - vl) / (2.0 * (a_max * b).sqrt())).max(0.0);
                    interact = (s_star / gap).powi(2);
                }
                let mut a = (a_max * (free - interact)).clamp(-9.0, a_max);
                // antecipa a curva: chega à linha já na velocidade da conversão escolhida (freada confortável),
                // em vez de entrar rápido e frear forte dentro do cruzamento
                if e < self.nl {
                    let cc = self.veh[i].choice;
                    if cc != NONE && cc != SINK {
                        let vt = self.eh[cc as usize].vmax;
                        if v > vt {
                            let rest = (self.eh[e].len - self.veh[i].s).max(0.5);
                            let need = (v * v - vt * vt) / (2.0 * rest);
                            if need > 0.6 * b {
                                a = a.min(-need.min(9.0));
                            }
                        }
                    }
                }
                // troca obrigatória sem vão à frente na faixa de destino: ajusta a velocidade para entrar atrás de quem está lá
                if e < self.nl && self.veh[i].mand && self.veh[i].lc_why == 4 && self.vex[i].blink_to != NONE && self.eh[e].len - self.veh[i].s < 120.0 {
                    let (ld, _) = self.around(self.vex[i].blink_to as usize, self.veh[i].s, i);
                    if let Some(j) = ld {
                        let a2 = self.idm(i, Some((self.veh[j].s - self.veh[j].vlen - self.veh[i].s, self.veh[j].v)));
                        a = a.min(a2.max(-3.0));
                    }
                }
                if a < -HARSH && self.veh[i].acc >= -HARSH {
                    self.stats.harsh_brakes += 1;
                }
                self.veh[i].acc = a;
            }
        }
        let mut corr_act = std::mem::take(&mut self.corr_act);
        self.corr_active(&mut corr_act);
        if !corr_act.is_empty() {
            self.corridor_accels(net, &corr_act);
        }
        lap!(2);
        // 2) integração
        let mut at_end = std::mem::take(&mut self.at_end);
        at_end.clear();
        for i in 0..n {
            if i % TOUCH == 0 {
                self.touch_metrics(i);
            }
            if !self.alive[i] {
                continue;
            }
            // chegou ao fim da aresta? (só os ônibus de linha usam baia; daqui até o passo 4 `s` só diminui)
            if self.veh[i].route != NONE && self.vex[i].in_bay != 0 {
                if self.veh[i].s >= self.eh[self.veh[i].edge as usize].len {
                    at_end.push(i as u32);
                }
                // na baia: parado fora da faixa, embarcando ou esperando brecha para voltar
                self.veh[i].v = 0.0;
                self.metrics.bus_sample(0.0, dt);
                self.stop_update(i, dt);
                if self.vex[i].dwell <= 0.0 && self.vex[i].in_bay != 0 {
                    self.veh[i].wait += dt;
                }
                continue;
            }
            let v = self.veh[i].v;
            let nv = (v + self.veh[i].acc * dt).max(0.0);
            self.veh[i].s += 0.5 * (v + nv) * dt;
            self.veh[i].v = nv;
            let l = &self.eh[self.veh[i].edge as usize];
            if self.veh[i].s >= l.len {
                at_end.push(i as u32);
            }
            if (self.veh[i].edge as usize) < self.nl {
                if l.fl & EF_CONTRA != 0 {
                    self.stats.contra_s += dt as f64;
                } else {
                    self.metrics.sample(l.node as usize, nv, dt, l.to as usize, l.len - self.veh[i].s);
                }
            }
            if self.veh[i].route != NONE {
                self.metrics.bus_sample(nv, dt);
            } else if self.veh[i].kind == KIND_MOTO {
                self.metrics.moto_sample(nv, dt);
            }
            if self.veh[i].route != NONE || self.veh[i].stop_car == 1 {
                self.stop_update(i, dt);
            }
            if nv < 0.3 && self.vex[i].dwell > 0.0 {
                // embarcando: não é espera (a fila justa e o zíper dos cruzamentos olham `wait`)
                self.veh[i].wait = 0.0;
            } else if nv < 0.3 {
                let w0 = self.veh[i].wait;
                self.veh[i].wait += dt;
                if self.veh[i].held_box {
                    self.stats.box_wait_s += dt as f64;
                }
                if self.veh[i].edge as usize >= self.nl {
                    if w0 < 2.0 && self.veh[i].wait >= 2.0 {
                        self.stats.box_stops += 1;
                        if self.overlap_log.is_some() {
                            let c = &self.conns[self.veh[i].edge as usize - self.nl];
                            let tl = &self.lanes[c.to as usize];
                            let line = format!("BOX veh={i} node={} osm={} kind={} s={:.1}/{:.1} to_len={:.1} to_sig={} to_n={} held_box={}", c.node, net.nodes[c.node as usize].osm_id, c.kind, self.veh[i].s, c.len, tl.len, self.end_state[tl.end_id as usize], self.eh[c.to as usize].list.len(), self.veh[i].held_box);
                            let mut line = line + &format!(" wait={:.0}\n          hist:", self.veh[i].wait);
                            for &(he, hs, hv, ok, sig) in self.hist.get(i).into_iter().flatten() {
                                let ed = if (he as usize) < self.nl { format!("L{he}") } else { format!("C{he}") };
                                line += &format!(" {ed} s={hs:.1} v={hv:.1} sig={sig}{}", if ok { "+" } else { "" });
                            }
                            self.overlap_log.as_mut().unwrap().push(line);
                        }
                    }
                    if self.veh[i].held_box && w0 <= OCC_DEADLOCK && self.veh[i].wait > OCC_DEADLOCK {
                        self.stats.occ_deadlocks += 1;
                    }
                }
            } else {
                self.veh[i].wait = 0.0;
            }
            // suaviza a troca lateral
            let l = self.veh[i].lat;
            if l != 0.0 {
                let step = 1.8 * dt;
                self.veh[i].lat = if l.abs() <= step { 0.0 } else { l - l.signum() * step };
            }
            if self.veh[i].cool > 0.0 {
                self.veh[i].cool -= dt;
            }
        }

        lap!(3);
        // 3) sem sobreposição na mesma aresta (do líder para trás)
        self.enforce_gaps();
        self.corridor_gaps(&corr_act);
        lap!(4);

        // 4) mudanças de aresta
        let mut movers = std::mem::take(&mut self.movers);
        movers.clear();
        for &i in &at_end {
            let v = &self.veh[i as usize];
            if v.s >= self.eh[v.edge as usize].len {
                movers.push((v.edge, i));
            }
        }
        self.at_end = at_end;
        movers.sort_by(|a, b| a.0.cmp(&b.0).then(self.veh[b.1 as usize].s.partial_cmp(&self.veh[a.1 as usize].s).unwrap()));
        for &(_, vid) in &movers {
            self.advance(net, vid as usize);
        }
        self.movers = movers;

        self.enforce_gaps();
        self.corridor_gaps(&corr_act);
        self.corr_act = corr_act;
        if self.overlap_log.is_some() {
            self.hist.resize(self.alive.len(), Default::default());
            for i in 0..self.alive.len() {
                let h = &mut self.hist[i];
                if !self.alive[i] {
                    h.clear();
                    continue;
                }
                if h.len() >= 30 {
                    h.pop_front();
                }
                let e = self.veh[i].edge as usize;
                let sig = if e < self.nl { self.end_state[self.eh[e].from as usize] } else { 9 };
                h.push_back((self.veh[i].edge, self.veh[i].s, self.veh[i].v, self.veh[i].enter_ok, sig));
            }
        }
        if self.tick % 5 == 0 {
            self.check_overlaps(net);
        }
        lap!(5);

        // 5) trocas de faixa
        for i in 0..n {
            if i % TOUCH == 0 {
                self.touch_lane_change(i);
            }
            if self.alive[i] && (self.veh[i].edge as usize) < self.nl && self.veh[i].cool <= 0.0 && (self.veh[i].route == NONE || self.vex[i].in_bay == 0) {
                self.consider_lane_change(i);
            }
        }
        lap!(6);
        self.time += dt as f64;
        self.tick += 1;
        {
            let lanes = &self.lanes;
            let segs = &net.segs;
            let fs = |d: usize| free_speed(&segs[d / 2]) * 0.9;
            let _ = lanes;
            let queued: u64 = self.pend_gates.iter().map(|&g| self.pending[g as usize].len() as u64).sum();
            self.metrics.end_tick(self.time, &fs, self.n_alive, queued);
        }
    }

    /// Conta pares de veículos com as carrocerias sobrepostas dentro de um mesmo cruzamento (retângulos orientados,
    /// teste de eixos separados). Só entre conversões que não saem da mesma faixa nem chegam à mesma faixa (essas já
    /// se ordenam como líder/seguidor). Cada par conta uma vez enquanto continuar sobreposto.
    fn check_overlaps(&mut self, net: &Net) {
        let mut inside = std::mem::take(&mut self.inside);
        inside.clear();
        let mut now = std::mem::take(&mut self.overlap_now);
        now.clear();
        for i in 0..self.alive.len() {
            if self.alive[i] && self.veh[i].edge as usize >= self.nl {
                inside.push((self.conns[self.veh[i].edge as usize - self.nl].node, i as u32));
            }
        }
        inside.sort_unstable();
        // carroceria = 4 círculos ao longo da trajetória real (a traseira pode ainda estar na faixa de chegada)
        let discs = |i: usize| -> ([[f32; 2]; 4], f32) {
            let e = self.veh[i].edge as usize;
            let mut p = [[0.0f32; 2]; 4];
            let r = match self.veh[i].kind { KIND_BUS => 1.2, KIND_MOTO => 0.5, _ => 0.85 };
            let span = (self.veh[i].vlen - 2.0 * r).max(0.0);
            for k in 0..4 {
                p[k] = self.path_pt(net, e, self.veh[i].s - r - span * k as f32 / 3.0);
            }
            (p, r - 0.05)
        };
        let hit = |a: &([[f32; 2]; 4], f32), b: &([[f32; 2]; 4], f32)| {
            let rr = (a.1 + b.1) * (a.1 + b.1);
            a.0.iter().any(|p| b.0.iter().any(|q| (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) < rr))
        };
        let mut new_pairs = (0, 0);
        let mut logs: Vec<(usize, usize)> = Vec::new();
        let mut logs_kind: Vec<(usize, usize)> = Vec::new();
        let mut g = 0;
        while g < inside.len() {
            let mut h = g + 1;
            while h < inside.len() && inside[h].0 == inside[g].0 {
                h += 1;
            }
            for a in g..h {
                let ia = inside[a].1 as usize;
                let ca = &self.conns[self.veh[ia].edge as usize - self.nl];
                let ra = discs(ia);
                for b in a + 1..h {
                    let ib = inside[b].1 as usize;
                    let cb = &self.conns[self.veh[ib].edge as usize - self.nl];
                    if ca.from == cb.from || ca.to == cb.to {
                        continue;
                    }
                    if hit(&ra, &discs(ib)) {
                        let k = (ia.min(ib) as u32, ia.max(ib) as u32);
                        if !self.overlap_prev.contains(&k) {
                            logs_kind.push((ia, ib));
                            if let Some(log) = &self.overlap_log {
                                let _ = log;
                                logs.push((ia, ib));
                            }
                        }
                        now.insert(k);
                    }
                }
            }
            g = h;
        }
        for &(a, b) in &logs_kind {
            let r = self.conflicts_of(net, self.veh[a].edge);
            if self.conf_flat[r].iter().any(|c| c.other == self.veh[b].edge && !c.merge) {
                new_pairs.0 += 1;
            } else {
                new_pairs.1 += 1;
            }
        }
        self.stats.junction_overlaps += new_pairs.0;
        self.stats.junction_overlaps_geom += new_pairs.1;
        for (a, b) in logs {
            let (ea, eb) = (self.veh[a].edge, self.veh[b].edge);
            let r = self.conflicts_of(net, ea);
            let cf = self.conf_flat[r].iter().find(|c| c.other == eb).copied();
            let (ca, cb) = (&self.conns[ea as usize - self.nl], &self.conns[eb as usize - self.nl]);
            let st = |c: &ConnRt| self.end_state[self.eh[c.from as usize].from as usize];
            let line = format!(
                "node={} osm={} kinds={}/{} sig={}/{} s={:.1}/{:.1} len={:.1}/{:.1} v={:.1}/{:.1} wait={:.1}/{:.1} box={}/{} conflict={}",
                ca.node, net.nodes[ca.node as usize].osm_id, ca.kind, cb.kind, st(ca), st(cb), self.veh[a].s, self.veh[b].s, ca.len, cb.len,
                self.veh[a].v, self.veh[b].v, self.veh[a].wait, self.veh[b].wait, self.vex[a].box_blocker, self.vex[b].box_blocker,
                cf.map_or("nenhum".to_string(), |c| format!("s_me={:.1} s_o={:.1} w={:.1}", c.s_me, c.s_other, c.w))
            );
            let pa = self.has_priority(ca, cb, false);
            let pb = self.has_priority(cb, ca, false);
            let mut line = line + &format!(" prio(b sobre a)={pa} prio(a sobre b)={pb}");
            for (tag, i) in [("a", a), ("b", b)] {
                line += &format!("\n          {tag}:");
                for (k, &(e, s, v, ok, _)) in self.hist.get(i).into_iter().flatten().enumerate() {
                    if k % 3 != 0 {
                        continue;
                    }
                    let ed = if (e as usize) < self.nl {
                        format!("L{}({:.0}m)", e, self.eh[e as usize].len)
                    } else {
                        let c = &self.conns[e as usize - self.nl];
                        format!("C{}[{}>{} n{}]", e, c.from, c.to, c.node)
                    };
                    line += &format!(" {ed} s={s:.1} v={v:.1}{}", if ok { "+" } else { "" });
                }
            }
            line += &format!("\n          a.conn from={} to={}  b.conn from={} to={}", ca.from, ca.to, cb.from, cb.to);
            self.overlap_log.as_mut().unwrap().push(line);
        }
        self.overlap_now = std::mem::replace(&mut self.overlap_prev, now);
        self.inside = inside;
    }

    /// Garante folga mínima entre veículos consecutivos nas arestas com 2+ veículos.
    fn enforce_gaps(&mut self) {
        for mi in 0..self.multi.len() {
            if mi % TOUCH == 0 {
                self.touch_multi(mi);
            }
            let e = self.multi[mi] as usize;
            let len = self.eh[e].list.len();
            if len < 2 {
                continue;
            }
            for k in (0..len - 1).rev() {
                let (a, b) = (self.eh[e].list[k] as usize, self.eh[e].list[k + 1] as usize);
                let limit = self.veh[b].s - self.veh[b].vlen - MIN_GAP;
                if self.veh[a].s > limit {
                    self.veh[a].s = limit.max(self.veh[a].s - 5.0);
                    self.veh[a].v = self.veh[a].v.min(self.veh[b].v);
                }
            }
        }
    }

    fn advance(&mut self, net: &Net, i: usize) {
        let _ = net;
        for _ in 0..4 {
            let e = self.veh[i].edge as usize;
            if self.veh[i].s < self.eh[e].len {
                return;
            }
            if e < self.nl {
                if self.vex[i].corr != NONE {
                    if !self.corr_to_conn(i) {
                        return;
                    }
                    continue; // a faixa pode ter mudado: refaz com ela
                }
                let cc = self.veh[i].choice;
                if cc == SINK {
                    if self.veh[i].route != NONE {
                        self.bus_finish(i);
                    } else {
                        self.stats.finished += 1;
                        let travel = self.time - self.t_spawn[i] as f64;
                        if self.veh[i].kind == KIND_MOTO {
                            self.stats.moto_finished += 1;
                            self.stats.moto_travel_sum += travel;
                        }
                        self.stats.travel_sum += travel;
                        self.metrics.trip_done(self.vex[i].origin as usize, self.vex[i].dest as usize, travel, self.t_free[i] as f64);
                    }
                    self.remove_vehicle(i);
                    return;
                }
                if cc == NONE && self.veh[i].route != NONE {
                    // ônibus sem conversão para o passo seguinte nesta faixa: espera no fim dela (a troca obrigatória
                    // e, depois de muito tempo, a conversão da faixa vizinha o levam adiante); nunca sai da rota
                    self.veh[i].s = self.eh[e].len - 0.01;
                    self.veh[i].v = 0.0;
                    return;
                }
                if cc == NONE {
                    // beco sem saída para a rota: fica parado até desistir
                    self.veh[i].s = self.eh[e].len - 0.01;
                    self.veh[i].v = 0.0;
                    if self.veh[i].wait > 40.0 {
                        self.stats.lost += 1;
                        self.remove_vehicle(i);
                    } else {
                        self.reroute_if_stuck(net, i);
                    }
                    return;
                }
                let end = self.eh[e].from as usize;
                if self.veh[i].moto_beh & MB_REDGO != 0 {
                    // avanço do vermelho de propósito (parcela da fase 9): não é furo por defeito
                    self.veh[i].moto_beh &= !MB_REDGO;
                    if self.end_state[end] == 1 {
                        self.stats.moto_red_go += 1;
                    }
                } else if self.end_state[end] == 1 && self.red_age[end] > 1.5 && !self.short_link(e, i) {
                    self.stats.red_runs += 1;
                    if self.red_log.len() < 40 { self.red_log.push((e as u32, self.veh[i].v, self.veh[i].choice, self.veh[i].wait, self.red_age[end])); }
                    if self.overlap_log.is_some() {
                        let mut line = format!(
                            "RED veh={i} lane={e} len={:.1} node={} osm={} v={:.1} wait={:.1} red_age={:.1} enter_ok={} breaker={} box={} kind={}",
                            self.eh[e].len, self.eh[e].to, net.nodes[self.eh[e].to as usize].osm_id, self.veh[i].v, self.veh[i].wait,
                            self.red_age[end], self.veh[i].enter_ok, self.vex[i].rule_breaker, self.vex[i].box_blocker, self.conns[cc as usize - self.nl].kind
                        );
                        line += "\n          hist:";
                        for &(he, hs, hv, ok, sig) in self.hist.get(i).into_iter().flatten() {
                            let ed = if (he as usize) < self.nl { format!("L{he}") } else { format!("C{he}") };
                            line += &format!(" {ed} s={hs:.1} v={hv:.1} sig={sig}{}", if ok { "+" } else { "" });
                        }
                        self.overlap_log.as_mut().unwrap().push(line);
                    }
                }
                {
                    let to = self.conns[cc as usize - self.nl].to as usize;
                    let room = self.eh[to].list.first().map_or(self.eh[to].len, |&j| self.veh[j as usize].s - self.veh[j as usize].vlen);
                    if room < self.veh[i].vlen + 1.0 && self.eh[to].list.first().map_or(false, |&j| self.veh[j as usize].v < 1.0) {
                        self.stats.box_entries += 1;
                        if self.vex[i].box_blocker {
                            self.stats.box_entries_blockers += 1;
                        }
                    }
                }
                let over = self.veh[i].s - self.eh[e].len;
                self.unlink(e, i);
                self.veh[i].edge = cc;
                self.veh[i].s = over;
                self.insert_sorted(cc, i);
                if self.veh[i].kind == KIND_MOTO && self.lanes[e].dir == 1 {
                    // na conversão o deslocamento lateral da moto fica no sistema da viagem (ver `pose_dir`)
                    self.veh[i].lat = -self.veh[i].lat;
                }
                self.sample_conn_delay(cc as usize - self.nl, self.time as f32 - self.t_due[i]);
                if !self.vex[i].left_gate {
                    self.vex[i].left_gate = true;
                    if self.veh[i].route == NONE {
                        let o = self.vex[i].origin as usize;
                        let st = &mut self.entry_stats[o];
                        st.0 += (self.t_spawn[i] - self.t_req[i]).max(0.0) as f64;
                        st.1 += (self.time as f32 - self.t_spawn[i]) as f64;
                        st.2 += 1;
                    }
                }
                self.multi.push(cc);
            } else {
                let c = &self.conns[e - self.nl];
                let to = c.to;
                let over = self.veh[i].s - self.eh[e].len;
                self.unlink(e, i);
                self.veh[i].edge = to;
                self.veh[i].s = over;
                self.insert_sorted(to, i);
                if self.veh[i].kind == KIND_MOTO && self.lanes[to as usize].dir == 1 {
                    self.veh[i].lat = -self.veh[i].lat;
                }
                self.t_due[i] = self.time as f32 + self.free_left(to as usize, over);
                self.veh[i].mand = false;
                self.vex[i].blink_to = NONE;
                self.multi.push(to);
                if self.lanes[to as usize].contra {
                    self.stats.contra_entries += 1;
                } else {
                    self.metrics.entered(self.eh[to as usize].node as usize);
                }
                if self.veh[i].route != NONE {
                    self.bus_enter(i, to as usize);
                }
                self.vex[i].stop_at = f32::NAN;
                self.choose_conn(i);
            }
        }
    }

    /// Parado no fim da faixa sem conversão para a rota: aceita a saída que mais aproxima do destino (em linha reta,
    /// retorno só se não houver outra) e deixa o roteador refazer o caminho a partir dela.
    fn reroute_if_stuck(&mut self, net: &Net, i: usize) {
        if self.veh[i].wait <= 12.0 || self.veh[i].route != NONE {
            return;
        }
        let e = self.veh[i].edge as usize;
        let goal = net.nodes[self.targets[self.vex[i].tgt as usize].node as usize].pos;
        let mut best: Option<(f64, u32)> = None;
        for &c in &self.lanes[e].conns {
            let cn = &self.conns[c as usize - self.nl];
            if cn.bus_only || cn.moto_only || (!self.drv(i).bus_ok && self.lanes[cn.to as usize].bus) {
                continue;
            }
            let p = net.nodes[self.eh[cn.to as usize].to as usize].pos;
            let d = len_v(sub(p, goal)) + if cn.kind == K_UTURN { 1e6 } else { 0.0 };
            if best.map_or(true, |b| d < b.0) {
                best = Some((d, c));
            }
        }
        if let Some((_, c)) = best {
            self.veh[i].choice = c;
        }
    }

    /// Melhor conversão (custo, conversão) entre as faixas vizinhas da mesma via, ignorando se a faixa atual a permite.
    fn best_neighbor_conn(&self, i: usize, drv: Drv) -> Option<(f32, u32)> {
        let e = self.veh[i].edge as usize;
        let (lo, hi) = self.lanes_of(e);
        let mut best: Option<(f32, u32)> = None;
        for cl in lo..hi {
            if cl == e {
                continue;
            }
            let (c, conn) = self.stay_cost_of(i, drv, cl);
            if conn != NONE && conn != SINK && c.is_finite() && best.map_or(true, |b| c < b.0) {
                best = Some((c, conn));
            }
        }
        best
    }

    fn consider_lane_change(&mut self, i: usize) {
        if self.vex[i].corr != NONE {
            self.corr_update(i);
            return;
        }
        let e = self.veh[i].edge as usize;
        let rest = self.eh[e].len - self.veh[i].s;
        // tempo de viagem anormal (voltas sem fim): vira "infrator" e, no limite, desiste
        let elapsed = self.time as f32 - self.t_spawn[i];
        let tf = self.t_free[i];
        let bus = self.veh[i].route != NONE;
        if self.vex[i].dwell > 0.0 {
            self.veh[i].cool = 0.5;
            return;
        }
        // ônibus de linha não viram infratores nem desistem (as paradas alongam a viagem; travado, aparece nos gargalos)
        if !bus && elapsed > (3.0 * tf).max(900.0) {
            self.vex[i].rule_breaker = true;
        }
        if !bus && elapsed > (6.0 * tf).max(1800.0) {
            self.stats.lost += 1;
            self.remove_vehicle(i);
            return;
        }
        let own = self.stay_cost_of(i, self.drv(i), e).0;
        // infração: parado no fim da faixa sem saída boa; quem não infringe só o faz depois de muito tempo preso
        if self.veh[i].choice != SINK && rest < 25.0 && self.veh[i].wait > 8.0 {
            if self.vex[i].rule_breaker || self.veh[i].wait > 45.0 {
                // compara em fluxo livre: a espera do próprio veículo (que entra no atraso medido da conversão dele)
                // não pode, sozinha, justificar a conversão proibida da faixa vizinha
                let free = Drv { app: false, ..self.drv(i) };
                let own_free = self.stay_cost_of(i, free, e).0;
                if let Some((cost, c)) = self.best_neighbor_conn(i, free) {
                    if !own_free.is_finite() || own_free - cost > 20.0 {
                        if self.veh[i].choice != c {
                            self.stats.illegal_moves += 1;
                        }
                        self.veh[i].choice = c;
                        self.veh[i].cool = 1.0;
                        // desiste da troca: sem isso a seta ficava ligada para sempre e quem está na faixa vizinha
                        // seguia cedendo a vez (cortesia) a quem nunca entra — e este, pela fila justa, cedia a ele
                        self.veh[i].mand = false;
                        self.vex[i].blink_to = NONE;
                        return;
                    }
                }
            }
            if !bus && !own.is_finite() && self.veh[i].wait > 90.0 {
                self.stats.lost += 1;
                self.remove_vehicle(i);
                return;
            }
        }
        // moto: corredor entre as faixas quando o trânsito ao lado está lento
        if self.veh[i].kind == KIND_MOTO && self.params.moto_corridor && self.try_corridor(i, own) {
            self.veh[i].cool = 1.0;
            return;
        }
        // ônibus com parada pendente neste passo: vai para a faixa dela (também no último passo, que termina em `SINK`)
        let stop_here = bus && self.drv(i).stop_step == self.vex[i].bstep;
        // troca de faixa para a faixa de menor custo até o destino (conta o custo de trocar)
        if self.veh[i].choice != SINK || stop_here {
            let (lo, hi) = self.lanes_of(e);
            let w = self.lane_w[e];
            let mut best = (own, e);
            for cl in lo..hi {
                if cl == e || !self.compatible(i, cl) {
                    continue;
                }
                let tot = self.stay_cost_of(i, self.drv(i), cl).0 + w * (cl as i32 - e as i32).unsigned_abs() as f32 * self.lc_mul(cl);
                // perto do nó só se muda de plano por um ganho grande (a árvore muda com o trânsito)
                if tot + if rest < 50.0 && own.is_finite() { 30.0 } else { 2.0 } < best.0 {
                    best = (tot, cl);
                }
            }
            self.veh[i].mand = best.1 != e;
            if best.1 != e {
                let target = if best.1 > e { e + 1 } else { e - 1 };
                let forced = rest < 40.0 || self.veh[i].wait > 6.0;
                self.veh[i].cool = if self.try_change(i, target, forced) { 1.0 } else { 0.4 };
                return;
            }
        }
        // discricionária (MOBIL): troca se o ganho próprio, descontado o incômodo causado aos outros, supera o limiar;
        // à direita é mais fácil e à esquerda mais difícil (CTB art. 29: a direita é dos mais lentos, ultrapassa-se pela esquerda)
        // (vizinhos e acelerações da faixa atual só quando precisa: em faixa única, ou sem faixa ao lado que sirva à rota,
        // não são usados; são funções puras, então adiar não muda nada)
        if stop_here {
            self.veh[i].cool = 1.5;
            return;
        }
        let mut mine: Option<(Option<usize>, Option<usize>)> = None;
        if self.veh[i].choice == SINK || rest < 60.0 {
            let (my_lead, my_foll) = self.around(e, self.veh[i].s, i);
            // atrás de quem está parado no ponto, ultrapassa também perto do fim da faixa (fora da linha contínua)
            let behind_stop = my_lead.is_some_and(|j| self.vex[j].dwell > 0.0) && rest > LC_SOLID_ZONE + 5.0;
            // e fica na faixa dela (sem ultrapassagem por conforto)
            if !behind_stop {
                self.veh[i].cool = 1.5;
                return;
            }
            mine = Some((my_lead, my_foll));
        }
        let (lo, hi) = self.lanes_of(e);
        // (aceleração atual, incômodo para quem vem atrás): quem vem atrás de mim hoje me segue; depois seguiria o meu líder
        let mut cur: Option<(f32, f32)> = None;
        let mut pick: Option<(f32, usize)> = None;
        for cl in [e as i32 - 1, e as i32 + 1] {
            if cl < lo as i32 || cl >= hi as i32 {
                continue;
            }
            let cl = cl as usize;
            if !self.compatible(i, cl) {
                continue;
            }
            // não troca para uma faixa que piora a rota
            let rc = self.stay_cost_of(i, self.drv(i), cl).0;
            if !rc.is_finite() || (own.is_finite() && rc > own + 5.0) {
                continue;
            }
            let (a_cur, d_old) = match cur {
                Some(c) => c,
                None => {
                    let (my_lead, my_foll) = match mine {
                        Some(m) => m,
                        None => self.around(e, self.veh[i].s, i),
                    };
                    let a_cur = self.idm(i, self.lead_gap(i, my_lead));
                    let d_old = my_foll.map_or(0.0, |f| {
                        let now = self.idm(f, Some((self.veh[i].s - self.veh[i].vlen - self.veh[f].s, self.veh[i].v)));
                        let after = self.idm(f, my_lead.map(|j| (self.veh[j].s - self.veh[j].vlen - self.veh[f].s, self.veh[j].v)));
                        after - now
                    });
                    cur = Some((a_cur, d_old));
                    (a_cur, d_old)
                }
            };
            let (ld, fl) = self.around(cl, self.veh[i].s, i);
            let a_new = self.idm(i, self.lead_gap(i, ld));
            // novo seguidor: segurança e incômodo
            let d_new = match fl {
                Some(f) => {
                    let gap_f = self.veh[i].s - self.veh[i].vlen - self.veh[f].s;
                    let with_me = self.idm(f, Some((gap_f, self.veh[i].v)));
                    if gap_f < 1.0 || with_me < -MOBIL_SAFE {
                        continue;
                    }
                    with_me - self.idm(f, ld.map(|j| (self.veh[j].s - self.veh[j].vlen - self.veh[f].s, self.veh[j].v)))
                }
                None => 0.0,
            };
            let bias = if cl > e { -MOBIL_BIAS } else { MOBIL_BIAS };
            let gain = a_new - a_cur + MOBIL_P * (d_new + d_old);
            if gain > MOBIL_TH + bias && pick.map_or(true, |p| gain > p.0) {
                pick = Some((gain, cl));
            }
        }
        if let Some((_, cl)) = pick {
            if self.try_change(i, cl, false) {
                self.veh[i].cool = 4.0;
                return;
            }
            self.veh[i].cool = 1.0;
            return;
        }
        self.veh[i].cool = 2.0;
    }

    /// Aceleração IDM do veículo `i` com o líder `lead` (folga, velocidade); sem líder = só o termo livre.
    /// Vão parado da IDM (m): a moto para mais perto (1 m) que carro e ônibus (2 m). O passo e as checagens de troca de
    /// faixa usam o mesmo valor; com valores diferentes, a moto parada a 1 m de quem quer entrar na frente dela parecia
    /// precisar de uma freada de ~9 m/s² e a entrada era recusada para sempre (impasse no fim do corredor).
    fn s0_of(&self, i: usize) -> f32 {
        if self.veh[i].kind == KIND_MOTO { 1.0 } else { 2.0 }
    }

    fn idm(&self, i: usize, lead: Option<(f32, f32)>) -> f32 {
        let v = self.veh[i].v;
        let v0 = self.desired_speed(i).max(0.5);
        let (a_max, b, t) = (self.veh[i].amax, self.veh[i].bcomf, self.veh[i].tgap);
        let mut x = 1.0 - (v / v0).powi(4);
        if let Some((gap, vl)) = lead {
            let s_star = self.s0_of(i) + (v * t + v * (v - vl) / (2.0 * (a_max * b).sqrt())).max(0.0);
            x -= (s_star / gap.max(0.1)).powi(2);
        }
        (a_max * x).clamp(-9.0, a_max)
    }

    /// Vizinhos na faixa `l` em torno da posição `s` (ignora `skip`): (líder, seguidor).
    fn around(&self, l: usize, s: f32, skip: usize) -> (Option<usize>, Option<usize>) {
        let list = &self.eh[l].list;
        let p = list.partition_point(|&j| self.veh[j as usize].s < s);
        let lead = list[p..].iter().map(|&j| j as usize).find(|&j| j != skip);
        let foll = list[..p].iter().rev().map(|&j| j as usize).find(|&j| j != skip);
        (lead, foll)
    }

    /// Folga até o líder de `i` (ou None) na faixa onde ele está.
    fn lead_gap(&self, i: usize, lead: Option<usize>) -> Option<(f32, f32)> {
        lead.map(|j| (self.veh[j].s - self.veh[j].vlen - self.veh[i].s, self.veh[j].v))
    }

    /// Cortesia: o veículo `i` (posição `k` na faixa `e`) é o primeiro atrás de alguém que pede para entrar na faixa
    /// dele (seta, troca obrigatória) e, se for cortês, passa a tratá-lo como líder, abrindo o vão.
    fn courtesy(&self, i: usize, e: usize, k: usize) -> Option<(f32, f32, usize)> {
        let lo = self.wants.partition_point(|w| (w.0 as usize) < e);
        let list = &self.eh[e].list;
        let mut best: Option<(f32, f32, usize)> = None;
        for &(lane, r) in &self.wants[lo..] {
            if lane as usize != e {
                break;
            }
            let r = r as usize;
            let ds = self.veh[r].s - self.veh[i].s;
            if ds <= 0.0 || ds > 40.0 {
                continue;
            }
            // só quem está logo atrás do ponto de entrada cede
            if k + 1 < list.len() && self.veh[list[k + 1] as usize].s < self.veh[r].s {
                continue;
            }
            if noise(self.vex[i].pseed, r as u32) < -1.0 + 2.0 * (1.0 - COURTESY) {
                continue;
            }
            let gap = self.veh[r].s - self.veh[r].vlen - self.veh[i].s;
            // a moto saindo do corredor cabe num vão menor (ela entra de lado, sem vir de trás)
            let min = if self.vex[r].corr != NONE { MIN_GAP } else { 1.0 };
            if gap > min && best.map_or(true, |b| gap < b.0) {
                best = Some((gap, self.veh[r].v, r));
            }
        }
        best
    }

    /// Faixas (intervalo de ids) do mesmo trecho e sentido que a faixa `e`.
    fn lanes_of(&self, e: usize) -> (usize, usize) {
        let l = &self.eh[e];
        (l.a as usize, l.a as usize + l.n as usize)
    }

    /// A faixa `cl` é utilizável por este veículo (ônibus só para ônibus em faixa exclusiva)?
    fn compatible(&self, i: usize, cl: usize) -> bool {
        !(self.eh[cl].fl & EF_BUS != 0 && self.veh[i].kind != KIND_BUS && !self.vex[i].bus_lane_ok)
    }

    fn try_change(&mut self, i: usize, to: usize, forced: bool) -> bool {
        let e = self.veh[i].edge as usize;
        if !self.compatible(i, to) {
            self.veh[i].lc_why = 1;
            return false;
        }
        // moto na contramão ao lado da faixa de destino (fase 9)
        if self.contra_by[to] != NONE && self.contra_busy(to) {
            self.veh[i].lc_why = 7;
            return false;
        }
        // não atravessa por cima de moto no corredor entre as duas faixas
        let c = e.min(to);
        if self.corr_ok[c] && !self.corr_veh[c].is_empty() && self.corr_blocks(c, self.veh[i].s, self.veh[i].vlen, self.veh[i].v) {
            self.veh[i].lc_why = 6;
            return false;
        }
        // linha contínua de aproximação (retenção/zebrado): não se troca de faixa nos últimos metros antes do nó
        // quem está parado há tempo na faixa errada (fila na retenção) acaba infringindo, como no restante da simulação
        if self.eh[e].len - self.veh[i].s < LC_SOLID_ZONE {
            if !(forced && self.veh[i].wait > 6.0) {
                self.veh[i].lc_why = 2;
                return false;
            }
            self.stats.solid_crossings += 1;
        }
        // seta: sinaliza antes de mudar; outra intenção recente não é trocada no meio do caminho
        let now = self.time as f32;
        if self.vex[i].blink_to != to as u32 || now - self.vex[i].blink_t > 8.0 {
            if self.vex[i].blink_to != NONE && self.vex[i].blink_to != to as u32 && now - self.vex[i].blink_t < 3.0 {
                self.veh[i].lc_why = 3;
                return false;
            }
            self.vex[i].blink_to = to as u32;
            self.vex[i].blink_t = now;
        }
        if now - self.vex[i].blink_t < if forced { LC_BLINK / 2.0 } else { LC_BLINK } {
            self.veh[i].lc_why = 3;
            return false;
        }
        let s = self.veh[i].s;
        let list = &self.eh[to].list;
        let p = list.partition_point(|&j| self.veh[j as usize].s < s);
        let margin = if forced { 0.5 } else { 1.0 };
        if let Some(&j) = list.get(p) {
            let j = j as usize;
            let gap = self.veh[j].s - self.veh[j].vlen - s;
            if gap < (4.0 + 0.4 * self.veh[i].v) * margin {
                self.veh[i].lc_why = 4;
                return false;
            }
        }
        if p > 0 {
            let f = list[p - 1] as usize;
            let gap = s - self.veh[i].vlen - self.veh[f].s;
            // preferência de quem já está na faixa de destino: o que vem atrás não pode precisar frear forte
            let need = (3.0 + self.veh[f].v * 0.9 + 1.5 * (self.veh[f].v - self.veh[i].v).max(0.0)) * margin;
            if gap < need {
                self.veh[i].lc_why = 5;
                return false;
            }
        }
        // executa
        let old_off = self.lanes[e].off;
        let new_off = self.lanes[to].off;
        self.unlink(e, i);
        self.vex[i].blink_to = NONE;
        self.veh[i].mand = false;
        self.veh[i].edge = to as u32;
        self.insert_sorted(to as u32, i);
        self.veh[i].lat += old_off - new_off;
        self.vex[i].stop_at = f32::NAN;
        self.choose_conn(i);
        self.stats.lane_changes += 1;
        true
    }

    // ---- geração de viagens

    /// Nascimentos devidos do par `i`→`j`: da matriz de carros (com ônibus e motos por `bus_share`/`moto_share`) ou,
    /// com `moto`, da matriz de motos (PRNG próprio no relógio de chegada).
    fn spawn_due(&mut self, i: usize, j: usize, moto: bool) {
        loop {
            let (due, rate) = if moto { (self.next_spawn_m[i][j], self.rate_m[i][j]) } else { (self.next_spawn[i][j], self.rate[i][j]) };
            if due > self.time {
                break;
            }
            if rate <= 0.0 || self.gates[i].is_empty() {
                if moto { self.next_spawn_m[i][j] = f64::INFINITY } else { self.next_spawn[i][j] = f64::INFINITY }
                break;
            }
            let gap = if moto { self.rng_moto.exp(rate) } else { 0.0 };
            // só nasce onde existe caminho até o destino (sorteia algumas entradas)
            let mut gate = self.pick_gate(i);
            for _ in 0..6 {
                if self.zone_reaches(j, gate as usize) && self.eh[gate as usize].len >= 15.0 {
                    break;
                }
                gate = self.pick_gate(i);
            }
            if !self.zone_reaches(j, gate as usize) || self.eh[gate as usize].len < 15.0 {
                self.stats.skipped += 1;
                if moto { self.next_spawn_m[i][j] += gap } else { self.next_spawn[i][j] += self.rng.exp(rate) }
                continue;
            }
            let kind = if moto {
                KIND_MOTO
            } else {
                // com linhas carregadas, os ônibus vêm só delas; com a matriz de motos, as motos vêm só dela
                let bus = if self.bus_plans.is_empty() { self.params.bus_share } else { 0.0 };
                let mot = if self.params.od_hourly_moto.is_empty() { self.params.moto_share } else { 0.0 };
                let u = self.rng.f() as f64;
                if u < bus / 100.0 { KIND_BUS } else if u < (bus + mot) / 100.0 { KIND_MOTO } else { KIND_CAR }
            };
            if !self.spawn_vehicle(gate, i as u16, j as u16, kind, self.time as f32, NONE) {
                if self.pending[gate as usize].len() < 200 {
                    if self.pending[gate as usize].is_empty() {
                        self.pend_gates.push(gate);
                    }
                    self.pending[gate as usize].push_back((i as u32, j as u16, kind, self.time as f32));
                    self.stats.queued += 1;
                }
            }
            if moto { self.next_spawn_m[i][j] += gap } else { self.next_spawn[i][j] += self.rng.exp(rate) }
        }
    }

    fn spawn(&mut self, net: &Net) {
        let _ = net;
        let nz = self.zone_ids.len();
        // filas de entrada (primeiro as pendentes)
        self.pend_gates.sort_unstable();
        for gi in 0..self.pend_gates.len() {
            let g = self.pend_gates[gi] as usize;
            while let Some(&(origin, dest, kind, t_req)) = self.pending[g].front() {
                if self.spawn_vehicle(g as u32, origin as u16, dest, kind, t_req, NONE) {
                    self.pending[g].pop_front();
                    self.stats.queued = self.stats.queued.saturating_sub(1);
                } else {
                    break;
                }
            }
        }
        let pending = &self.pending;
        self.pend_gates.retain(|&g| !pending[g as usize].is_empty());
        for i in 0..nz {
            if self.row_next[i] > self.time {
                continue; // nenhum par desta origem tem nascimento devido
            }
            for j in 0..nz {
                self.spawn_due(i, j, false);
            }
            self.row_next[i] = self.next_spawn[i].iter().copied().fold(f64::INFINITY, f64::min);
        }
        if !self.params.od_hourly_moto.is_empty() {
            for i in 0..nz {
                if self.row_next_m[i] > self.time {
                    continue;
                }
                for j in 0..nz {
                    self.spawn_due(i, j, true);
                }
                self.row_next_m[i] = self.next_spawn_m[i].iter().copied().fold(f64::INFINITY, f64::min);
            }
        }
        if !self.bus_plans.is_empty() {
            self.spawn_buses();
        }
    }

    // ------------------------------------------------------------------ saída

    /// Posição (x, y, rumo) do veículo `i`.
    /// Posição da frente do veículo e direção unitária (dx, dy).
    /// Ponto da trajetória na aresta `e` a `s` m do começo; negativo numa conversão = ainda na faixa de chegada.
    fn path_pt(&self, net: &Net, e: usize, s: f32) -> [f32; 2] {
        if e >= self.nl {
            let c = &self.conns[e - self.nl];
            if s < 0.0 {
                let l = c.from as usize;
                return self.path_pt(net, l, self.eh[l].len + s);
            }
            let p = bez8(&c.curve, (s / c.len).clamp(0.0, 1.0));
            return [p[0] as f32, p[1] as f32];
        }
        let l = &self.lanes[e];
        let s = s.clamp(0.0, l.len);
        let a = if l.dir == 0 { l.a0 as f64 + s as f64 } else { l.a0 as f64 - s as f64 };
        let (p, t) = net.segs[l.seg as usize].poly.at(a);
        let q = add(p, mul(right(t), l.off as f64));
        [q[0] as f32, q[1] as f32]
    }

    fn pose_dir(&self, net: &Net, i: usize) -> (f32, f32, f32, f32) {
        let e = self.veh[i].edge as usize;
        if e < self.nl {
            let l = &self.lanes[e];
            let seg = &net.segs[l.seg as usize];
            let s = self.veh[i].s.clamp(0.0, l.len);
            let a = if l.dir == 0 { l.a0 as f64 + s as f64 } else { l.a0 as f64 - s as f64 };
            let (p, t) = seg.poly.at(a);
            let sign = if l.dir == 0 { 1.0 } else { -1.0 };
            let off = if self.vex[i].corr != NONE { self.corr_mid(self.vex[i].corr as usize) } else { l.off };
            let q = add(p, mul(right(t), (off + self.veh[i].lat) as f64));
            (q[0] as f32, q[1] as f32, (t[0] * sign) as f32, (t[1] * sign) as f32)
        } else {
            let c = &self.conns[e - self.nl];
            let u = (self.veh[i].s / c.len).clamp(0.0, 1.0);
            let p = bez8(&c.curve, u);
            let q = bez8(&c.curve, (u + 0.02).min(1.0));
            let p0 = bez8(&c.curve, (u - 0.02).max(0.0));
            let d = norm(sub(q, p0));
            // moto: deslocamento lateral que sobrou da faixa (ou do corredor) de chegada, no sistema da viagem
            let p = if self.veh[i].kind == KIND_MOTO && self.veh[i].lat != 0.0 { add(p, mul(right(d), self.veh[i].lat as f64)) } else { p };
            (p[0] as f32, p[1] as f32, d[0] as f32, d[1] as f32)
        }
    }

    fn pose(&self, net: &Net, i: usize) -> (f32, f32, f32) {
        let (x, y, dx, dy) = self.pose_dir(net, i);
        (x, y, dy.atan2(dx))
    }

    /// Estado dos veículos indexado pelo slot (o id do veículo é a posição): 6 floats por slot,
    /// [x, y, dx, dy, velocidade, comprimento, tipo] da frente do veículo (tipo: `KIND_CAR`, `KIND_BUS`, `KIND_MOTO`).
    /// Slot livre = tudo zero (comprimento 0).
    pub fn snapshot(&self, net: &Net, out: &mut Vec<f32>) {
        out.clear();
        out.resize(self.alive.len() * SNAP_STRIDE, 0.0);
        for i in 0..self.alive.len() {
            if !self.alive[i] {
                continue;
            }
            let (x, y, dx, dy) = self.pose_dir(net, i);
            out[i * SNAP_STRIDE..(i + 1) * SNAP_STRIDE].copy_from_slice(&[x, y, dx, dy, self.veh[i].v, self.veh[i].vlen, self.veh[i].kind as f32]);
        }
    }

    /// Rota restante do veículo `i` até a zona de destino: (pontos xy planos, id da zona, tipo, velocidade, espera).
    pub fn track(&self, net: &Net, i: usize) -> Option<(Vec<f32>, i64, u8, f32, f32)> {
        if i >= self.alive.len() || !self.alive[i] {
            return None;
        }
        let bus = self.veh[i].route != NONE;
        let dest = self.vex[i].tgt as usize;
        let zone_dest = self.vex[i].dest as usize;
        let mut pts: Vec<V2> = Vec::new();
        let (x, y, _) = self.pose(net, i);
        pts.push([x as f64, y as f64]);
        let lane_pts = |l: &LaneRt, from_s: f32| -> Vec<V2> {
            let seg = &net.segs[l.seg as usize];
            let mut v = if l.dir == 0 {
                seg.poly.slice(l.a0 as f64 + from_s as f64, l.a0 as f64 + l.len as f64)
            } else {
                let mut v = seg.poly.slice(l.a0 as f64 - l.len as f64, l.a0 as f64 - from_s as f64);
                v.reverse();
                v
            };
            if v.len() >= 2 {
                let m = miter(&v);
                // `off` é medido à direita do eixo no sentido do trecho; para dir 1 a lista foi invertida (direita trocada)
                let off = if l.dir == 0 { l.off as f64 } else { -(l.off as f64) };
                for (p, d) in v.iter_mut().zip(m) {
                    *p = add(*p, mul(d, off));
                }
            }
            v
        };
        let curve_pts = |c: &ConnRt, from_u: f32| -> Vec<V2> {
            let n = 10;
            (0..=n).map(|k| from_u + (1.0 - from_u) * k as f32 / n as f32).map(|u| {
                let p = bez8(&c.curve, u);
                [p[0], p[1]]
            }).collect()
        };
        let e = self.veh[i].edge as usize;
        // motorista da projeção: para o ônibus, o passo do plano e a parada pendente avançam junto com o traçado
        // (o `bus_stay` só enxerga `PLAN_LOOK` passos à frente do passo dado)
        let mut d = self.drv(i);
        let mut d_stop = self.vex[i].bstop as usize;
        let advance = |d: &mut Drv, d_stop: &mut usize, l: usize| {
            if !bus {
                return;
            }
            let p = &self.bus_plans[d.route as usize];
            let k = d.step as usize;
            if k + 1 < p.dirseg.len() && p.dirseg[k + 1] == self.eh[l].node {
                d.step += 1;
            }
            while d.stop_step != NONE && d.stop_step < d.step {
                *d_stop += 1;
                (d.stop_step, d.stop_lane) = p.stops.get(*d_stop).map_or((NONE, NONE), |st| (st.step, st.lane));
            }
        };
        // faixa onde o traçado continua depois da parte atual
        let mut cur: Option<usize> = None;
        if e < self.nl {
            let l = &self.lanes[e];
            pts.extend(lane_pts(l, self.veh[i].s));
            let mut cc = self.veh[i].choice;
            if cc == NONE {
                // sem conversão escolhida: mostra a da melhor faixa vizinha
                let (lo, hi) = self.lanes_of(e);
                let mut best = (f32::INFINITY, NONE);
                for cl in lo..hi {
                    let r = self.stay_cost(d, cl);
                    if r.0 < best.0 {
                        best = r;
                    }
                }
                cc = best.1;
            }
            if cc != NONE && cc != SINK {
                let c = &self.conns[cc as usize - self.nl];
                pts.extend(curve_pts(c, 0.0));
                cur = Some(c.to as usize);
            }
        } else {
            let c = &self.conns[e - self.nl];
            pts.extend(curve_pts(c, (self.veh[i].s / c.len).clamp(0.0, 1.0)));
            cur = Some(c.to as usize);
        }
        // o ônibus percorre o plano inteiro (até o fim da linha); o carro, até o destino
        let max_guard = if bus { self.bus_plans[d.route as usize].dirseg.len() * 2 + 10 } else { 600 };
        let mut guard = 0;
        while let Some(l) = cur {
            guard += 1;
            if guard > max_guard {
                break;
            }
            advance(&mut d, &mut d_stop, l);
            pts.extend(lane_pts(&self.lanes[l], 0.0));
            if !bus && self.eh[l].to == self.targets[dest].node {
                break;
            }
            // na faixa de menor custo (considerando o custo de trocar) segue-se a melhor conversão
            let (lo, hi) = self.lanes_of(l);
            let w = self.lane_w[l];
            let mut best = (f32::INFINITY, NONE);
            for cl in lo..hi {
                let r = self.stay_cost(d, cl);
                let tot = r.0 + w * (cl as i32 - l as i32).unsigned_abs() as f32;
                if tot < best.0 {
                    best = (tot, r.1);
                }
            }
            if best.1 == NONE || best.1 == SINK {
                break;
            }
            let c = &self.conns[best.1 as usize - self.nl];
            pts.extend(curve_pts(c, 0.0));
            cur = Some(c.to as usize);
        }
        let flat: Vec<f32> = pts.iter().flat_map(|p| [p[0] as f32, p[1] as f32]).collect();
        let zone = if bus { -1 } else { self.zone_ids[zone_dest] };
        Some((flat, zone, self.veh[i].kind, self.veh[i].v, self.veh[i].wait))
    }

    /// Relatório consolidado (JSON) da execução até agora.
    pub fn report(&self, net: &Net) -> serde_json::Value {
        let queued: u64 = self.pending.iter().map(|q| q.len() as u64).sum();
        let mut r = self.metrics.report(&self.zone_ids, &|n| net.nodes[n].osm_id, self.time - self.start_time, self.n_alive, queued, self.stats.spawned);
        // Atraso dos que ainda circulam (tempo decorrido menos o que levariam em fluxo livre até aqui) e dos
        // que esperam para entrar na rede: sem isso, um gargalo "melhora" a média só dos que conseguiram chegar.
        let mut alive_delay = 0.0f64;
        for i in 0..self.alive.len() {
            // os ônibus de linha têm as métricas próprias (`bus_report`)
            if !self.alive[i] || self.veh[i].route != NONE {
                continue;
            }
            let e = self.veh[i].edge as usize;
            let lane_ref = if e < self.nl { e } else { self.conns[e - self.nl].from as usize };
            let remaining = self.dist(self.vex[i].tgt as usize, lane_ref, self.vex[i].app);
            let remaining = if remaining.is_finite() { remaining } else { 0.0 };
            let free_so_far = (self.t_free[i] - remaining).max(0.0) as f64;
            alive_delay += ((self.time - self.t_spawn[i] as f64) - free_so_far).max(0.0);
        }
        let queue_delay: f64 = self.pending.iter().flat_map(|q| q.iter()).map(|p| (self.time - p.3 as f64).max(0.0)).sum();
        let finished_delay = r["totalDelayVehH"].as_f64().unwrap_or(0.0);
        let total_h = finished_delay + alive_delay / 3600.0 + queue_delay / 3600.0;
        let gen = (self.stats.spawned + queued).max(1) as f64;
        r["aliveDelayVehH"] = serde_json::json!(alive_delay / 3600.0);
        r["queueDelayVehH"] = serde_json::json!(queue_delay / 3600.0);
        r["totalDelayAllVehH"] = serde_json::json!(total_h);
        r["meanDelayAll"] = serde_json::json!(total_h * 3600.0 / gen);
        r["meanSpeedKmh"] = serde_json::json!(self.metrics.mean_speed_kmh());
        r["boxEntries"] = serde_json::json!(self.stats.box_entries);
        r["boxWaitVehH"] = serde_json::json!(self.stats.box_wait_s / 3600.0);
        r["junctionOverlaps"] = serde_json::json!(self.stats.junction_overlaps + self.stats.junction_overlaps_geom);
        if !self.bus_plans.is_empty() {
            r["bus"] = self.bus_report();
        }
        r
    }
    /// Razão média de velocidade por trecho direcionado em toda a execução (0..254; 255 = sem dados).
    pub fn run_ratio(&self, net: &Net) -> Vec<u8> {
        let fs = |d: usize| free_speed(&net.segs[d / 2]) * 0.9;
        self.metrics.run_ratio(&fs)
    }

    /// Estado de verificação dos testes: (aresta, s, v) por veículo vivo.
    /// Diagnóstico: veículos na frente da faixa parados há mais de `min_wait` s.
    pub fn stuck_report(&mut self, net: &Net, min_wait: f32) -> Vec<String> {
        let mut out = Vec::new();
        for e in 0..self.nl {
            let Some(&j) = self.eh[e].list.last() else { continue };
            let j = j as usize;
            if self.veh[j].wait < min_wait {
                continue;
            }
            let cc = self.veh[j].choice;
            let ok = if cc == NONE || cc == SINK { cc == SINK } else { self.may_enter(net, j, cc) };
            let l = &self.lanes[e];
            if cc < SINK {
                let to = self.conns[cc as usize - self.nl].to as usize;
                let tl = &self.lanes[to];
                let f = self.eh[to].list.first().map(|&k| { let k = k as usize; format!("first(veh{} s={:.1} len={:.1} v={:.1} wait={:.0} choice={})", k, self.veh[k].s, self.veh[k].vlen, self.veh[k].v, self.veh[k].wait, self.veh[k].choice) });
                out.push(format!("   -> exit lane {} seg {} dir {} idx {} n={} {:?}", to, tl.seg, tl.dir, tl.idx, self.eh[to].list.len(), f));
            }
            out.push(format!(
                "veh {} lane {} seg {} dir {} idx {} s={:.1}/{:.1} v={:.1} wait={:.0} choice={} kind={} end_state={} may_enter={} why={} nlane_veh={} dest={}",
                j, e, l.seg, l.dir, l.idx, self.veh[j].s, l.len, self.veh[j].v, self.veh[j].wait,
                if cc == NONE { "NONE".into() } else if cc == SINK { "SINK".into() } else { format!("conn{}", cc) },
                if cc < SINK { self.conns[cc as usize - self.nl].kind as i32 } else { -1 },
                self.end_state[l.end_id as usize], ok, REASON.with(|r| r.get()), self.eh[e].list.len(), self.vex[j].dest
            ));
        }
        out
    }

    /// Texto curto do motivo do último bloqueio em `may_enter` (para depuração).
    pub fn reason_text(code: u32) -> &'static str {
        match code {
            1 => "sem conversão para a rota",
            2 => "semáforo vermelho",
            3 => "semáforo amarelo (consegue parar)",
            4 => "saída ocupada (sem 6–7 m livres no começo da faixa de destino)",
            5 => "conversão ocupada (veículo ainda na curva)",
            6 => "convergência: outro veículo chega antes à mesma faixa",
            7 => "veículo dentro do cruzamento cruza o caminho",
            8 => "cede a quem tem preferência (brecha insuficiente)",
            9 => "fila justa: outro veículo espera há mais tempo pela mesma saída",
            10 => "placa Pare: ainda não parou na linha",
            11 => "cruzamento ocupado: veículo parado ou passando no ponto de conflito",
            12 => "contramão: a faixa do lado tem quem vem de frente",
            13 => "moto na contramão ao lado da faixa de saída",
            _ => "",
        }
    }

    /// Primeiro da faixa, liberado para entrar (`may_enter`) mas parado: o que faz de líder virtual dele (o mais perto
    /// entre os obstáculos de `leader`, ocupação à frente e cortesia). (texto, quem segura ou -1)
    fn hold_of(&mut self, net: &Net, i: usize) -> Option<(String, i64)> {
        let e = self.veh[i].edge as usize;
        let cc = self.veh[i].choice;
        if e >= self.nl || cc == NONE || cc == SINK || self.veh[i].v >= 0.5 {
            return None;
        }
        let k = self.eh[e].list.iter().position(|&x| x as usize == i)?;
        let rest = self.eh[e].len - self.veh[i].s;
        let mut best: Option<(f32, String, i64)> = None;
        let mut offer = |gap: f32, txt: String, who: i64| {
            if best.as_ref().map_or(true, |b| gap < b.0) {
                best = Some((gap, txt, who));
            }
        };
        let ahead = self.ahead_stop_at(net, i, cc, rest);
        if ahead.is_finite() {
            let (code, who) = (REASON.with(|r| r.get()), BLOCKER.with(|b| b.get()));
            offer(ahead, format!("no nó seguinte, logo depois da faixa curta à frente: {}", Self::reason_text(code)), who);
        }
        let to = self.conns[cc as usize - self.nl].to as usize;
        let clen = self.eh[cc as usize].len;
        if let Some(&j) = self.eh[cc as usize].list.first() {
            let j = j as usize;
            offer(rest + self.veh[j].s - self.veh[j].vlen, "veículo à frente ainda na curva".into(), j as i64);
        } else if let Some(&j) = self.eh[to].list.first() {
            let j = j as usize;
            offer(rest + clen + self.veh[j].s - self.veh[j].vlen, "fila logo depois do cruzamento".into(), j as i64);
        }
        let tl = &self.lanes[to];
        if tl.len < 30.0 && !self.short_link(to, i) && self.end_state[tl.end_id as usize] == 1 {
            offer(rest + clen + tl.len - 0.5, "faixa curta à frente com semáforo fechado".into(), -1);
        }
        if rest < 40.0 {
            if let Some(o) = self.occ_obstacle(net, i, cc, -rest) {
                offer(o.0, "ponto de conflito à frente ocupado".into(), o.2 as i64);
            }
        }
        if let Some(c) = self.courtesy(i, e, k) {
            offer(c.0, "dá passagem a quem sinaliza para entrar na faixa".into(), c.2 as i64);
        }
        best.map(|b| (b.1, b.2))
    }

    /// Estado detalhado de um veículo (JSON) para depuração.
    pub fn explain(&mut self, net: &Net, i: usize) -> serde_json::Value {
        use serde_json::json;
        if i >= self.alive.len() || !self.alive[i] {
            return serde_json::Value::Null;
        }
        let e = self.veh[i].edge as usize;
        let on_lane = e < self.nl;
        let kind_name = |k: u8| match k {
            K_LEFT => "esquerda",
            K_STRAIGHT => "em frente",
            K_RIGHT => "direita",
            _ => "retorno",
        };
        let (seg_way, seg_name, lane_idx, lane_len, lane_to, end_state, red_age, lane_rank) = if on_lane {
            let l = &self.lanes[e];
            let sg = &net.segs[l.seg as usize];
            let nm = net.names.get(sg.name as usize).cloned().unwrap_or_default();
            (sg.way_id, nm, l.idx as i64, l.len, l.to_node, self.end_state[l.end_id as usize], self.red_age[l.end_id as usize], l.rank)
        } else {
            let c = &self.conns[e - self.nl];
            let l = &self.lanes[c.from as usize];
            let sg = &net.segs[l.seg as usize];
            let nm = net.names.get(sg.name as usize).cloned().unwrap_or_default();
            (sg.way_id, nm, -1, c.len, c.node, 0, 0.0, c.rank)
        };
        // líder (a moto no corredor não está na lista da faixa: o líder é a moto seguinte do corredor)
        let in_corr = self.vex[i].corr != NONE;
        let list = if in_corr { self.corr_veh[self.vex[i].corr as usize].clone() } else { self.eh[e].list.to_vec() };
        let k = list.iter().position(|&x| x as usize == i).unwrap_or(0);
        let front = k + 1 == list.len();
        let leader = if !front {
            let j = list[k + 1] as usize;
            Some(json!({ "id": j, "gap": self.veh[j].s - self.veh[j].vlen - self.veh[i].s, "v": self.veh[j].v, "wait": self.veh[j].wait }))
        } else {
            None
        };
        let rest = self.eh[e].len - self.veh[i].s;
        // decisão de entrada no cruzamento
        let cc = self.veh[i].choice;
        let mut enter = serde_json::Value::Null;
        if on_lane && front && cc != NONE && cc != SINK {
            let ok = self.may_enter(net, i, cc);
            let code = REASON.with(|r| r.get());
            let blocker = BLOCKER.with(|b| b.get());
            let held = if ok { self.hold_of(net, i) } else { None };
            enter = json!({
                "ok": ok, "code": code, "reason": Self::reason_text(code), "blocker": if ok { -1 } else { blocker },
                "held": held.map(|(reason, by)| json!({ "reason": reason, "blocker": by })),
            });
        }
        let choice = if cc == NONE {
            json!("nenhuma")
        } else if cc == SINK {
            json!("destino (sai da rede)")
        } else {
            let c = &self.conns[cc as usize - self.nl];
            json!({ "conn": cc, "kind": kind_name(c.kind), "len": c.len, "pen": c.pen, "livePen": self.live_pen[cc as usize - self.nl], "measuredDelay": self.conn_delay[cc as usize - self.nl], "toLane": c.to, "toIdx": self.lanes[c.to as usize].idx })
        };
        // custo até o destino da faixa atual e das vizinhas
        let tgt = self.vex[i].tgt as usize;
        let own = if on_lane { self.stay_cost(self.drv(i), e).0 } else { f32::INFINITY };
        let mut lanes_cost = Vec::new();
        if on_lane {
            let (lo, hi) = self.lanes_of(e);
            for cl in lo..hi {
                let (c, conn) = self.stay_cost(self.drv(i), cl);
                lanes_cost.push(json!({ "idx": self.lanes[cl].idx, "here": cl == e, "cost": if c.is_finite() { json!(c) } else { json!(null) }, "conn": if conn == NONE || conn == SINK { json!(null) } else { json!(kind_name(self.conns[conn as usize - self.nl].kind)) } }));
            }
        }
        let elapsed = self.time as f32 - self.t_spawn[i];
        let bus = self.veh[i].route != NONE;
        let remaining = {
            let lane_ref = if on_lane { e } else { self.conns[e - self.nl].from as usize };
            if bus { self.bus_remaining(i, lane_ref) } else { self.dist(tgt, lane_ref, self.vex[i].app) }
        };
        let line = if bus {
            let p = &self.bus_plans[self.veh[i].route as usize];
            json!({
                "linha": self.bus_lines[p.line as usize].numero,
                "passo": self.vex[i].bstep,
                "passos": p.dirseg.len(),
                "proximaParada": self.vex[i].bstop,
                "paradas": p.stops.len(),
                "embarcando": self.vex[i].dwell.max(0.0),
                "proximaParadaNome": self.next_stop_name(i),
                "tempoEmbarcando": self.bacc[i][0],
                "naBaia": self.vex[i].in_bay != 0,
            })
        } else {
            serde_json::Value::Null
        };
        // parcelas de comportamento da moto (fase 9), na ordem de `MB_*`
        let moto_parcels: Vec<&str> = [(MB_RED, "vermelho"), (MB_BUS, "faixaOnibus"), (MB_CONTRA, "contramao"), (MB_FAST, "corredorRapido")]
            .iter()
            .filter(|(b, _)| self.veh[i].moto_beh & b != 0)
            .map(|&(_, n)| n)
            .collect();
        let in_contra = (self.veh[i].edge as usize) < self.nl && self.lanes[self.veh[i].edge as usize].contra;
        json!({
            "id": i,
            "kind": match self.veh[i].kind { KIND_BUS => "ônibus", KIND_MOTO => "moto", _ => "carro" },
            "bus": line,
            "origin": if bus { json!(null) } else { json!(self.zone_ids[self.vex[i].origin as usize]) },
            "dest": if bus { json!(null) } else { json!(self.zone_ids[self.vex[i].dest as usize]) },
            "targetNode": if bus { json!(null) } else { json!(net.nodes[self.targets[tgt].node as usize].osm_id) },
            "where": if in_corr { "corredor" } else if on_lane { "faixa" } else { "dentro do cruzamento" },
            "way": seg_way,
            "street": seg_name,
            "laneIdx": lane_idx,
            "s": self.veh[i].s,
            "len": lane_len,
            "rest": rest,
            "front": front,
            "v": self.veh[i].v,
            "vDesired": self.desired_speed(i),
            "acc": self.veh[i].acc,
            "wait": self.veh[i].wait,
            "len_m": self.veh[i].vlen,
            "leader": leader,
            "choice": choice,
            "enter": enter,
            "signal": match end_state { 0 => "sem semáforo", 1 => "vermelho", 2 => "amarelo", _ => "verde" },
            "redAge": red_age,
            "rank": lane_rank,
            "toNode": net.nodes[lane_to as usize].osm_id,
            "laneChangeCooldown": self.veh[i].cool.max(0.0),
            "laneChangeBlock": lc_block_text(self.veh[i].lc_why),
            "costOwn": if own.is_finite() { json!(own) } else { json!(null) },
            "lanes": lanes_cost,
            "ruleBreaker": self.vex[i].rule_breaker,
            "boxBlocker": self.vex[i].box_blocker,
            "motoParcels": moto_parcels,
            "inContra": in_contra,
            "heldByBox": self.veh[i].held_box,
            "elapsed": elapsed,
            "freeTime": self.t_free[i],
            "remainingFree": if remaining.is_finite() { json!(remaining) } else { json!(null) },
            "delay": (elapsed - (self.t_free[i] - if remaining.is_finite() { remaining } else { 0.0 })).max(0.0),
        })
    }

    /// Veículos na frente de faixa parados há mais tempo (para achar gargalos): [{id, wait, reason, blocker, street}].
    /// Depuração: estado de troca de faixa do veículo `i`.
    pub fn lc_state(&self, i: usize) -> String {
        let e = self.veh[i].edge as usize;
        let costs: Vec<String> = if e < self.nl { let (lo, hi) = self.lanes_of(e); (lo..hi).map(|cl| format!("{cl}:{:.0}", self.stay_cost(self.drv(i), cl).0)).collect() } else { vec![] };
        format!("#{i} edge {e} s {:.1} v {:.1} wait {:.0} lc_why {} blink_to {} blink_age {:.1} cool {:.1} mand {} choice {} rb {} custos {costs:?}", self.veh[i].s, self.veh[i].v, self.veh[i].wait, self.veh[i].lc_why, self.vex[i].blink_to as i64, self.time as f32 - self.vex[i].blink_t, self.veh[i].cool, self.veh[i].mand, self.veh[i].choice, self.vex[i].rule_breaker)
    }

    /// Depuração: veículos parados há mais de `min_wait` s cujo líder efetivo é a cortesia a quem pede para entrar.
    pub fn courtesy_stuck(&mut self, min_wait: f32) -> Vec<String> {
        let mut out = Vec::new();
        for e in 0..self.nl {
            let list = self.eh[e].list.to_vec();
            for (k, &i) in list.iter().enumerate() {
                let i = i as usize;
                if self.veh[i].wait < min_wait {
                    continue;
                }
                if let Some(c) = self.courtesy(i, e, k) {
                    let own = if k + 1 < list.len() { let j = list[k + 1] as usize; self.veh[j].s - self.veh[j].vlen - self.veh[i].s } else { self.eh[e].len - self.veh[i].s };
                    if c.0 < own {
                        let r = self.wants.iter().find(|w| w.0 as usize == e && (self.veh[w.1 as usize].s - self.veh[w.1 as usize].vlen - self.veh[i].s - c.0).abs() < 1e-3).map(|w| w.1 as usize);
                        let rinfo = r.map(|r| format!("#{r} faixa {} s {:.1} resto {:.1} wait {:.0} why {} mand {} lc_why {}", self.veh[r].edge, self.veh[r].s, self.eh[self.veh[r].edge as usize].len - self.veh[r].s, self.veh[r].wait, lc_block_text(self.veh[r].lc_why), self.veh[r].mand, self.veh[r].lc_why));
                        out.push(format!("#{i} faixa {e} s {:.1} resto {:.1} wait {:.0} pos {k}/{} cortesia gap {:.2} (próprio {:.1}) -> {rinfo:?}", self.veh[i].s, self.eh[e].len - self.veh[i].s, self.veh[i].wait, list.len(), c.0, own));
                    }
                }
            }
        }
        out
    }

    /// Depuração: o que segura o veículo `i` agora (texto, id de quem segura ou -1).
    pub fn who_holds(&mut self, net: &Net, i: usize) -> (String, i64) {
        let e = self.veh[i].edge as usize;
        if self.vex[i].corr != NONE {
            return (format!("#{i} moto no corredor {} (faixa {e}) resto {:.1} v {:.1}", self.vex[i].corr, self.eh[e].len - self.veh[i].s, self.veh[i].v), -1);
        }
        let list = self.eh[e].list.to_vec();
        let k = list.iter().position(|&x| x as usize == i).unwrap_or(0);
        let where_ = if e < self.nl { format!("faixa {} resto {:.1}", e, self.eh[e].len - self.veh[i].s) } else { format!("conv {} s {:.1}/{:.1} node {}", e, self.veh[i].s, self.eh[e].len, self.conns[e - self.nl].node) };
        let base = format!("#{i} {where_} v {:.1} wait {:.0} bb {}", self.veh[i].v, self.veh[i].wait, self.vex[i].box_blocker);
        if k + 1 < list.len() {
            let j = list[k + 1] as usize;
            return (format!("{base} -> líder gap {:.1}", self.veh[j].s - self.veh[j].vlen - self.veh[i].s), j as i64);
        }
        if e < self.nl {
            let cc = self.veh[i].choice;
            if cc == NONE || cc == SINK {
                return (format!("{base} -> sem conversão"), -1);
            }
            let ok = self.may_enter(net, i, cc);
            let code = REASON.with(|r| r.get());
            let b = BLOCKER.with(|b| b.get());
            if ok {
                // pode entrar mas está parado: o que faz de líder virtual
                let k = self.eh[e].list.iter().position(|&x| x as usize == i).unwrap();
                let rest = self.eh[e].len - self.veh[i].s;
                let ahead = self.ahead_stop_at(net, i, cc, rest);
                let occ = if rest < 40.0 { self.occ_obstacle(net, i, cc, -rest) } else { None };
                let ct = self.courtesy(i, e, k);
                let wants: Vec<(u32, u32, f32)> = self.wants.iter().filter(|w| w.0 as usize == e).map(|w| (w.1, self.veh[w.1 as usize].edge, self.veh[w.1 as usize].s - self.veh[i].s)).collect();
                let lead = self.leader(net, i, e, k, true);
                return (format!("{base} -> entra? sim conv {cc} rest {rest:.1} acc {:.2} | leader {lead:?} ahead {ahead:.1} occ {occ:?} cortesia {ct:?} wants {wants:?}", self.veh[i].acc), -1);
            }
            return (format!("{base} -> entra? {ok} motivo {code} conv {cc}"), b);
        }
        // na conversão: frente da faixa de saída, ou ponto de conflito ocupado
        let to = self.conns[e - self.nl].to as usize;
        if let Some(&j) = self.eh[to].list.first() {
            let j = j as usize;
            let gap = self.eh[e].len - self.veh[i].s + self.veh[j].s - self.veh[j].vlen;
            if gap < 8.0 {
                return (format!("{base} -> saída gap {gap:.1}"), j as i64);
            }
        }
        let r = self.conflicts_of(net, e as u32);
        for cf in self.conf_flat[r].iter() {
            if cf.merge || self.veh[i].s > cf.s_me - cf.w {
                continue;
            }
            if let Some(j) = self.occ_by(cf, 0.0, i, false) {
                return (format!("{base} -> ocupação (conflito conv {})", cf.other), j as i64);
            }
        }
        (format!("{base} -> ?"), -1)
    }

    pub fn stuck_list(&mut self, net: &Net, n: usize) -> Vec<serde_json::Value> {
        use serde_json::json;
        let mut cand: Vec<(f32, usize, usize)> = Vec::new();
        for e in 0..self.nl {
            if let Some(&j) = self.eh[e].list.last() {
                let j = j as usize;
                if self.veh[j].wait >= 5.0 {
                    cand.push((self.veh[j].wait, j, e));
                }
            }
        }
        cand.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        cand.truncate(n);
        let mut out = Vec::new();
        for (w, j, e) in cand {
            let cc = self.veh[j].choice;
            let (ok, code, blocker) = if cc == NONE || cc == SINK {
                (false, if cc == NONE { 1 } else { 0 }, -1)
            } else {
                let ok = self.may_enter(net, j, cc);
                (ok, REASON.with(|r| r.get()), BLOCKER.with(|b| b.get()))
            };
            // liberado mas parado: o que de fato o segura
            let held = if ok { self.hold_of(net, j) } else { None };
            let sg = &net.segs[self.lanes[e].seg as usize];
            out.push(json!({
                "id": j, "wait": w, "ok": ok, "reason": Self::reason_text(code), "code": code, "blocker": blocker,
                "held": held.map(|(reason, by)| json!({ "reason": reason, "blocker": by })),
                "street": net.names.get(sg.name as usize).cloned().unwrap_or_default(),
                "signal": self.end_state[self.eh[e].from as usize],
            }));
        }
        out
    }

    pub fn lane_info(&self, e: usize) -> String {
        let l = &self.lanes[e];
        format!("lane {} seg {} dir {} idx {} len {:.1} to_node {} end_id {} end_state {} conns {:?}", e, l.seg, l.dir, l.idx, l.len, l.to_node, l.end_id, self.end_state[l.end_id as usize], l.conns)
    }

    pub fn od_of(&self, i: usize) -> Option<(u16, u16, u32, f32)> {
        if i < self.alive.len() && self.alive[i] { Some((self.vex[i].origin, self.vex[i].dest, self.veh[i].edge, self.veh[i].s)) } else { None }
    }

    pub fn debug_vehicles(&self) -> Vec<(u32, f32, f32, f32)> {
        (0..self.alive.len()).filter(|&i| self.alive[i]).map(|i| (self.veh[i].edge, self.veh[i].s, self.veh[i].v, self.veh[i].vlen)).collect()
    }
    pub fn edge_lists(&self) -> Vec<Vec<u32>> {
        self.eh.iter().map(|e| e.list.to_vec()).collect()
    }
    pub fn vehicle_s(&self, i: u32) -> (f32, f32) {
        (self.veh[i as usize].s, self.veh[i as usize].vlen)
    }
    /// Impressão digital do estado (testes): duas versões com o mesmo resultado dão o mesmo número, bit a bit.
    #[cfg(test)]
    pub fn fingerprint(&self) -> u64 {
        let mut h = 0xcbf29ce484222325u64;
        let mut put = |x: u32| h = (h ^ x as u64).wrapping_mul(0x100000001b3).rotate_left(23);
        for i in (0..self.veh.len()).filter(|&i| self.alive[i]) {
            let v = &self.veh[i];
            for x in [i as u32, v.edge, v.choice, self.vex[i].blink_to, v.enter_ok as u32] {
                put(x);
            }
            for x in [v.s, v.v, v.acc, v.wait, v.cool, v.lat] {
                put(x.to_bits());
            }
        }
        format!("{:?}", self.stats).bytes().for_each(|b| put(b as u32));
        h
    }
    pub fn lane_count(&self) -> usize {
        self.nl
    }
    pub fn end_state_of(&self, end: u32) -> u8 {
        self.end_state[end as usize]
    }
}

/// O mais próximo de dois líderes (folga, velocidade).
fn min_lead(a: Option<(f32, f32)>, b: Option<(f32, f32)>) -> Option<(f32, f32)> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if y.0 < x.0 { y } else { x }),
        (x, None) => x,
        (None, y) => y,
    }
}

fn len_v(a: V2) -> f64 {
    len(a)
}

/// Bézier cúbica (8 floats) no parâmetro `t`.
/// Caixa (x0, y0, x1, y1) dos pontos de controle de uma curva de `bez8`: contém a curva inteira.
fn ctrl_box(c: &[f32; 8]) -> [f32; 4] {
    let (mut b0, mut b1, mut b2, mut b3) = (c[0], c[1], c[0], c[1]);
    for k in 1..4 {
        let (x, y) = (c[2 * k], c[2 * k + 1]);
        b0 = b0.min(x);
        b1 = b1.min(y);
        b2 = b2.max(x);
        b3 = b3.max(y);
    }
    [b0, b1, b2, b3]
}

fn bez8(c: &[f32; 8], t: f32) -> V2 {
    let u = 1.0 - t;
    let (a, b, d, e) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    [(a * c[0] + b * c[2] + d * c[4] + e * c[6]) as f64, (a * c[1] + b * c[3] + d * c[5] + e * c[7]) as f64]
}

/// Interseção de dois segmentos, devolvendo os parâmetros t, u em (0,1).
fn seg_cross_t(a: V2, b: V2, c: V2, d: V2) -> Option<(f64, f64)> {
    let r = sub(b, a);
    let s = sub(d, c);
    let den = cross(r, s);
    if den.abs() < 1e-12 {
        return None;
    }
    let t = cross(sub(c, a), s) / den;
    let u = cross(sub(c, a), r) / den;
    (t >= 0.0 && t <= 1.0 && u >= 0.0 && u <= 1.0).then_some((t, u))
}
