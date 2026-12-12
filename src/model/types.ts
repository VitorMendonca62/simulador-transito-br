/** Dados da rede devolvidos pelo núcleo WASM (todos em metros locais, Y para baixo). */

export interface MeshData {
  pos: Float32Array
  idx: Uint32Array
}

/** Conteúdo desenhável de um ladrilho (malhas locais + pontos de nós). */
export interface TileData {
  id: number
  asphalt: MeshData
  bus: MeshData
  white: MeshData
  yellow: MeshData
  /** vértices intermediários das vias, nós menores e cruzamentos (xy) */
  shape: Float32Array
  minor: Float32Array
  major: Float32Array
  /** asfalto e marcações de vias elevadas (pontes/viadutos), desenhados acima do térreo */
  hi: { asphalt: MeshData; bus: MeshData; white: MeshData; yellow: MeshData }
}
export interface TileUpdate {
  dirty: TileData[]
  removed: number[]
}

/** Conexões de um único nó, geradas sob demanda pelo núcleo (layout dos antigos arrays globais). */
export interface NodeConns {
  node: number
  n: number
  /** [nó, faixaOrigem, faixaDestino, tipo, estado] x n */
  u32: Uint32Array
  /** Bézier x8 por conexão */
  f32: Float32Array
  /** estado padrão (antes das edições) por conexão */
  base: Uint8Array
}

export interface SignalPhase {
  green: number
  yellow: number
  allRed: number
  /** ids de ponta (seg*2 + 0 início, seg*2 + 1 fim) que recebem verde nesta fase */
  ends: number[]
}

export interface SignalEnd {
  end: number
  /** chave estável da aproximação (way:de:para:lado) */
  key: string
  x: number
  y: number
  a: number
}

export interface SignalDef {
  node: number
  /** id OSM do nó (estável entre reconstruções) */
  osm: number
  /** código do semáforo na base externa (CTTU), quando os semáforos vêm dela */
  ext?: number | null
  /** defasagem do ciclo (s) */
  offset: number
  phases: SignalPhase[]
  ends: SignalEnd[]
}

export interface NetworkMeta {
  bounds: [number, number, number, number]
  /** origem da projeção: [lat_centro, lon_centro, metros por grau de longitude] */
  geo: [number, number, number]
  counts: { nodes: number; segments: number; lanes: number; connections: number; signals: number }
  names: string[]
  signals: SignalDef[]
  /** origem dos semáforos: `ext` = base oficial da CTTU, `osm` = tags do OpenStreetMap */
  signalSource?: 'ext' | 'osm'
}

export interface NetworkData {
  meta: NetworkMeta
  nodeXY: Float32Array
  nodeInfo: Uint32Array // [grau, flags(bit0 semáforo, bit1 travessia)]
  nodeOsm: Float64Array
  nodeEnds: Uint32Array
  nodeEndOff: Uint32Array
  segU32: Uint32Array // [from,to,lf,lb,hw,name,flags,maxspeed,laneBase] x9
  laneU32: Uint32Array // [seg,dir,idx,from,to,bus] x6
  laneF32: Float32Array // [sx,sy,sdx,sdy,ex,ey,edx,edy] x8
  /** ladrilhos regenerados nesta (re)construção e ladrilhos que ficaram vazios */
  tiles: TileUpdate
  labels: Float32Array // [x,y,ang,len,rank,name,width] x7
  segKeys: Float64Array // [way, nóOsmInicial, nóOsmFinal] x3, orientação original
  segW: Float32Array // largura da faixa (m) por trecho
  segCuts: Float32Array // recuos [início, fim] x2 por trecho (m)
  segPts: Float32Array // eixo dos trechos (xy), offsets em segPtsOff
  segPtsOff: Uint32Array
}

/** colunas da série por minuto do núcleo (`SERIES_COLS` em core/src/sim/metrics.rs): t, vivos, concluídos, vel. média,
 * fila de entrada, vel. dos ônibus de linha, vel. das motos */
export const SERIES_COLS = 7
export const SEG_STRIDE = 9
export const LANE_STRIDE = 6
export const CONN_STRIDE = 5

export const KIND_LEFT = 0
export const KIND_STRAIGHT = 1
export const KIND_RIGHT = 2
export const KIND_UTURN = 3

export type WorkerIn =
  | { type: 'import'; buffer: ArrayBuffer; name: string; edits?: string }
  | { type: 'edit'; edits: string }
  | { type: 'demand'; id: number; json: string }
  | { type: 'nodeConns'; id: number; node: number }
  | { type: 'connEdits'; json: string }
  | { type: 'prioEdits'; json: string }
  | { type: 'approaches'; id: number; node: number }
  | { type: 'simInit'; json: string }
  | { type: 'simRun'; running: boolean; speed: number }
  | { type: 'simStop' }
  /** a UI aplicou e pintou o último quadro da simulação: o worker pode enviar o próximo */
  | { type: 'simAck' }
  | { type: 'simHeat'; kind: number }
  | { type: 'simTrack'; veh: number | null }
  | { type: 'simStepBy'; seconds: number }
  | { type: 'simStuck'; id: number; n: number }
  | { type: 'simHist'; id: number; bucket: number }
  /** linhas de ônibus para desenhar e para o painel (resposta: json `{lines, stops, summary}`, f32 pontos, u32 inícios) */
  | { type: 'transit'; id: number }
  | { type: 'stopInfo'; id: number; stop: string }
  | { type: 'transitEdits'; json: string }
  /** relatório por linha junto das estatísticas (1 Hz), só enquanto o painel Linhas está aberto */
  | { type: 'simBus'; on: boolean }
export type WorkerOut =
  | { type: 'done'; data: NetworkData; ms: number }
  | { type: 'error'; message: string }
  | { type: 'sim'; time: number; stats: SimStats; buf: Float32Array; heat?: Uint8Array; series?: Float32Array; histLen?: number; track?: string; bus?: string }
  | { type: 'simEnded'; reason: string }
  | { type: 'simReady'; error?: string }
  /**
   * uma vez por segundo: tempo acumulado calculando a simulação e memória do WASM; com a simulação rodando, também
   * o pior passo (ms), o tempo parado esperando os workers de rotas (ms), o maior intervalo entre quadros enviados (ms)
   * (e a maior demora da tela em confirmar um quadro) e o ritmo obtido e o pedido (s simulados por s real) no último segundo
   */
  | { type: 'perf'; busyMs: number; at: number; wasmBytes: number; stepMax?: number; waitMs?: number; gapMax?: number; ackMax?: number; pace?: number; speed?: number }
  | { type: 'result'; id: number; json?: string; u32?: Uint32Array; f32?: Float32Array; u8?: Uint8Array; error?: string }

/** Worker da simulação -> worker de rotas (`router.worker.ts`). `gen` descarta respostas de uma simulação anterior. */
export type RouterIn =
  | { type: 'graph'; gen: number; bytes: Uint8Array }
  | { type: 'trees'; gen: number; init: boolean; pen?: Float32Array; cm?: Float32Array; zones: { zone: number; targets: Uint32Array }[] }
export type RouterOut =
  | { type: 'tree'; gen: number; init: boolean; zone: number; dist: Float32Array }
  | { type: 'error'; gen: number; message: string }

/** Estado de uma conexão de faixa (connU32[c*5+4]). */
export const CONN_BLOCKED = 0 // proibida por restrição OSM (vermelho)
export const CONN_ALLOWED = 1 // ligada
export const CONN_ABSENT = 2 // candidata não ligada (só aparece ao arrastar)
export const CONN_BUS = 3 // ligada só para ônibus (exceção das linhas de ônibus ou restrição com ônibus isentos)
/** Conexão ligada (para todos ou só para ônibus). */
export const connOn = (st: number) => st === CONN_ALLOWED || st === CONN_BUS

/** Estatísticas da simulação (1 Hz). */
export interface SimStats {
  time: number
  alive: number
  spawned: number
  finished: number
  lost: number
  queued: number
  meanTravel: number
  /** velocidade média (km/h) ponderada pelo tempo de veículo, desde o início */
  meanSpeedKmh?: number
  redRuns: number
  laneChanges: number
  illegalMoves?: number
  /** trocas de faixa na linha contínua antes do nó (preso na fila da faixa errada) */
  solidCrossings?: number
  /** freadas acima de 5 m/s² */
  harshBrakes?: number
  /** viagens da matriz que não nasceram (sem caminho da origem ao destino) */
  skipped?: number
  /** entradas no cruzamento sem espaço para sair (CTB art. 45) e quantas foram de quem "fecha o cruzamento" */
  boxEntries?: number
  boxEntriesBlockers?: number
  /** veículos que ficaram parados (> 2 s) dentro de um cruzamento */
  boxStops?: number
  /** veículos-segundo parados à espera de um cruzamento ocupado */
  boxWait?: number
  /** carrocerias sobrepostas dentro de cruzamentos: trajetórias que se cruzam / curvas próximas demais */
  junctionOverlaps?: number
  junctionOverlapsGeom?: number
  /** impasses dentro do cruzamento desfeitos ignorando a ocupação */
  occDeadlocks?: number
  /** ônibus de linha: em circulação, viagens concluídas, velocidade comercial (km/h), paradas atendidas e perdidas */
  busesActive?: number
  busTripsDone?: number
  busSpeedKmh?: number
  busStops?: number
  busStopsMissed?: number
  /** carros da parcela que pararam no ponto de ônibus */
  carsAtBusStop?: number
  /** motos na rede, nascidas e concluídas (também contadas em alive/spawned/finished) */
  motosActive?: number
  motoSpawned?: number
  motoFinished?: number
  /** motos no corredor agora e entradas no corredor desde o início */
  motosInCorridor?: number
  corridorEntries?: number
  /** motos da parcela que avançaram o vermelho com o cruzamento livre */
  motoRedGo?: number
  /** motos andando na contramão agora e entradas na contramão */
  motosContra?: number
  contraEntries?: number
}

/** Ônibus de linha no `explain`. */
export interface BusVehInfo {
  linha: string
  passo: number
  passos: number
  proximaParada: number
  paradas: number
  proximaParadaNome: string
  embarcando: number
  tempoEmbarcando: number
  naBaia: boolean
}

/** Estado detalhado de um veículo (depuração), vindo de `Sim::explain`. */
export interface VehicleInfo {
  id: number
  kind: string
  /** ônibus de linha: sem zonas (null) e com `bus` */
  origin: number | null
  dest: number | null
  targetNode: number | null
  bus?: BusVehInfo | null
  where: string
  way: number
  street: string
  laneIdx: number
  s: number
  len: number
  rest: number
  front: boolean
  v: number
  vDesired: number
  acc: number
  wait: number
  leader: { id: number; gap: number; v: number; wait: number } | null
  choice: string | { conn: number; kind: string; len: number; pen: number; toLane: number; toIdx: number }
  /** `held`: liberado para entrar mas parado — o que de fato o segura (faixa curta à frente, cortesia, ocupação…) */
  enter: { ok: boolean; code: number; reason: string; blocker: number; held?: { reason: string; blocker: number } | null } | null
  signal: string
  redAge: number
  rank: number
  toNode: number
  laneChangeCooldown: number
  laneChangeBlock: string
  costOwn: number | null
  lanes: { idx: number; here: boolean; cost: number | null; conn: string | null }[]
  ruleBreaker: boolean
  /** este motorista "fecha o cruzamento" */
  boxBlocker?: boolean
  /** parcelas da moto: "vermelho", "faixaOnibus", "contramao", "corredorRapido" */
  motoParcels?: string[]
  inContra?: boolean
  /** parado esperando um ponto de conflito ocupado */
  heldByBox?: boolean
  elapsed: number
  freeTime: number
  remainingFree: number | null
  delay: number
}
