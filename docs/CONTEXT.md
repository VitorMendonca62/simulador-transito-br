# Simulador de Trânsito BR — Contexto do Projeto

> Arquivo de contexto persistente. Atualize sempre que uma decisão mudar.
> Última atualização: 2026-10-16 (fase 1 implementada).

## Visão do produto
Ferramenta web (roda no navegador, precisa ser muito otimizada) para **gerentes testarem mudanças viárias** e analisarem o impacto no trânsito, com **comportamento brasileiro** (CTB/CONTRAN, mão direita).
Tudo deve ser customizável no fim: quantidade de faixas, fluxo, criação de vias, criação/modificação de semáforos, proibição de conversões etc.

## Pedido original (fase 1)
1. Mapa construído a partir do grafo do OpenStreetMap.
2. Botão para importar mapa `.osm` ou `.pbf`.
3. Camada de semáforos alterável (toggle + edição de tempos).
4. Sinalização horizontal: faixas brancas e amarelas, faixa de pedestre, linha de retenção.
5. Nome das ruas visível.
6. Nós das vias visíveis.
7. Clicar num nó de cruzamento mostra, estilo **TM:PE (Cities: Skylines)**, os caminhos possíveis (frente, esquerda, direita…) com ícones de seta e **curvas tracejadas** entre faixas. Não precisa pintar seta no chão; só aparece ao selecionar.
8. Semáforos no mapa.
9. (Futuro) Editor completo + simulação de veículos + análise.

Referência visual: fundo escuro com grid, asfalto cinza-escuro, nós como círculos (verde = ponta/forma, laranja com halo = cruzamento), curvas tracejadas verdes, setas amarelas (↑ ↱) acima do nó.

## Decisões técnicas
| Tema | Decisão |
|---|---|
| Render | **PixiJS v8 (WebGL)**, fundo escuro estilizado, sem tiles externos |
| UI | **Vite + TypeScript + React** (React só para painéis; motor do mapa fora do React) |
| Núcleo | **Rust → WebAssembly** (`core/`, wasm-pack, roda em Web Worker): parse OSM/PBF, grafo, faixas/conexões, geometria, depois simulação |
| Escala | Bairro/região (dezenas de milhares de nós), processado no navegador |
| Semáforos | Padrão: tags `highway=traffic_signals` do OSM. Botão **Importar semáforos da CTTU** (modo Semáforo) troca pela base oficial (`public/data/semaforos_cttu.json`, gerada por `scripts/semaforos_recife/`), encaixada nos nós por `core/src/extsig.rs`; a escolha vai nas edições (`signalSource`), no autosave e nos cenários. Fora do Recife ficam os do OSM. Tempos/fases continuam sintéticos (a CTTU não publica planos); os nós de um mesmo código CTTU formam um controlador só (`conn::build_signals`): mesmo ciclo e defasagem. **Encaixe automático** (`extsig.rs`): só viram semáforo nós de cruzamento com 2+ entradas (sem nós de passagem/bifurcação), até 30 m do ponto, mais as pistas auxiliares até 60 m que cruzam duas das mesmas vias (segunda passada, depois que todo ponto pegou os seus nós). **Fases automáticas** (`main_vs_cross`): via principal (classe × faixas) × transversal; principal e transversal pelo nome (as duas mãos juntas), o resto (alças, ruelas) pelo eixo mais próximo; 60 s de verde divididos pela capacidade, principal com 30–40 s. Eixo único (travessia, inclusive em mão única) sempre ganha a fase de pedestres; antes, travessia em mão única ficava verde o tempo todo. Cruzamentos conferidos à mão em `scripts/semaforos_recife/ajustes_manuais.json` (`nos` OSM, `pontos` [lat,lon], `fases` por nome de via ou `way:<id>`, `"*"` = resto, `[]` = pedestres; `proibir` [way de origem, way de destino] vira restrição `no_turn` nos nós; `setas` troca o `turn:lanes` de um way), mesclados no JSON por `aplicar_ajustes.py` (roda sozinho, sem baixar nada; `gerar_semaforos.py` também aplica): hoje Agamenon × Paissandu/Joaquim Inácio (069, com a alça da Paissandu para a auxiliar), Henrique Dias (068), Dom Bosco (174, sem a conversão da pista central para a Joaquim Nabuco), José Luís da Silveira Barros (711), Rui Barbosa (037), João Asfora (672); Av. Norte × Vasco da Gama/Padre Lemos (066); Dom Bosco × Manoel Borba/Paissandu (028); Antônio de Góes × Manoel de Brito (103, sem a alça); Estado de Israel × Lins Petit × Joaquim Inácio (653); Abdias de Carvalho × João Ivo (132) e × 15 de Março/Tijucas/Serra da Canastra (422). Diagnóstico: teste ignorado `cttu_ajustes_recife` (`CTTU_IDS=66,28` lista outros controladores, `CTTU_CONNS=1` as conversões de cada nó) |
| Linhas de ônibus | `public/data/onibus_recife.json`, gerado por `scripts/onibus_recife/` a partir do **GTFS oficial do Grande Recife** (itinerário = shape, paradas, horário de cada viagem do dia útil de referência). Itinerário recortado pelo mapa do app e casado com os ways do `mapa-recife.osm.gz`: `ways` com sinal = sentido, `lacunas` onde o mapa não liga dois ways, polilinha simplificada (10 m), paradas como metros no trecho, `partidas` = segundos do dia de entrada no trecho. Relações `route=bus` do OSM não são usadas. **Exceções para ônibus** (`excecoes` em `ajustes_manuais.json`: `incluir` vias `service`, `ligar` dois nós, `mao_dupla`, `conversao`; mais `incluir_auto` do gerador) valem no casamento e no núcleo. Núcleo (`core/src/transit.rs`): `import_osm_full(bytes, semáforos, linhas)` aplica as exceções no OSM bruto antes do `BaseCache`; `Network::transit_fit` encaixa cada trecho como sequência de trechos dirigidos (sob demanda depois de cada edição; desliga com aviso o que não encaixa; paradas na faixa da direita). Conversão só de ônibus = `CONN_BUS` (3), ignorada por carros e pelo roteador. Restrição com `except=bus` vira `CONN_BUS`. Cobertura em `data/onibus_recife/relatorio_onibus.md`; método em `metodologia_onibus.md`. **Simulação** (`core/src/sim/bus.rs`, versão 2 fase 5): com linhas (`SimInit.bus`, preenchido por `start_sim_ext`; `busLines` padrão ligado), o `busShare` vale 0 e cada viagem nasce no horário do GTFS (± `busJitter`), segue o caminho encaixado por um plano de custo por (passo, faixa) e para nos pontos (embarque = mín + 2,5 s × Poisson(`busPaxPeak` × fator da hora da OD), limitado a [`busDwellMin`, `busDwellMax`]); `CONN_BUS` entra na simulação só com linhas, depois das conversões ligadas. Parcelas `busLaneCarPct` e `busStopCarPct` (padrão 0). Métricas por linha em `Sim::bus_report` / `sim_bus_report`. Baia (fase 6): o ônibus sai da faixa para embarcar e volta com brecha (cabem 2). **Interface** (fase 6): opção "Linhas de ônibus" ao abrir o Recife (`transitSource: "recife"` no payload; o worker usa `import_osm_full`), camada `buses` (`engine/BusLayer.ts`), painel **Linhas de ônibus** (`ui/LinesPanel.tsx`: ligar/desligar, cor, fator de frequência por hora sobre o GTFS, métricas por linha, cartão da parada, ferramenta Editar paradas = modo `stops` do `MapView`). Edições das linhas (`TransitEdits`, `model/transit.ts`) vão ao núcleo por `set_transit_edits` sem reconstruir a rede, ficam no IDB (`transit-source`, `transit-edits`) e no cenário (`transitSource`, `transit`) |
| Persistência | Cenário em **JSON versionado** exportável + **autosave em IndexedDB**; sem backend por enquanto |
| Regras BR | Amarelo separa sentidos opostos; branco separa faixas do mesmo sentido; ciclo verde/amarelo/vermelho; rotatórias (`junction=roundabout`, prioridade de quem circula); faixas de ônibus (`busway`, `lanes:bus`) |

Toolchain disponível: Node 24, rustc 1.98, wasm-pack, target `wasm32-unknown-unknown`.

## Arquitetura
```
core/                      # crate Rust (cdylib, wasm-bindgen)
  src/lib.rs               # API: load_osm(bytes, fmt) -> NetworkHandle; getters de buffers
  src/osm/{xml,pbf}.rs     # quick-xml + osmpbf (sem rayon); filtra highway/signals/crossing/restrictions
  src/projection.rs        # lat/lon -> metros locais
  src/network.rs           # split de ways em nós de cruzamento, segmentos, faixas
  src/connections.rs       # LaneConnections, turn:lanes, restrictions, curvas Bézier
  src/geometry.rs          # offset de polylines, polígonos de interseção, marcações -> vertex buffers
  src/spatial.rs           # índice espacial para hit-test (rstar)
  src/scenario.rs          # serde -> JSON versionado
src/
  workers/core.worker.ts   # carrega WASM, devolve Float32Array/Uint32Array como transferables
  main.tsx, App.tsx        # shell React
  ui/                      # ImportButton, LayerPanel, NodeInspector, SignalPanel
  engine/MapView.ts        # Pixi Application, câmera pan/zoom, culling por chunks, LOD
  engine/layers/           # RoadLayer, MarkingLayer, LabelLayer, NodeLayer, SignalLayer, TurnOverlay
  model/                   # types.ts (espelho do core), store.ts (zustand), persistence.ts (idb-keyval)
```
Princípios de performance: geometria estática gerada no Rust e enviada pronta (zero cópia) → `Mesh` estáticos no Pixi (nada de `Graphics` redesenhado por frame); LOD por zoom; culling espacial; nós via instancing/ParticleContainer.

## Modelo de dados
- `Node {id, x, y, osmId, kind: junction|shape|endpoint, signalId?}`
- `Segment {id, from, to, points[], name, highway, oneway, lanesFwd, lanesBwd, width, busLanes, maxspeed, roundabout}` — ways OSM quebradas nos cruzamentos.
- `Lane {segmentId, index, dir, type: car|bus, turnTags}` — usa `turn:lanes`; senão heurística (esquerda → esq/frente, direita → dir/frente).
- `LaneConnection {fromLane, toLane, kind: straight|left|right|uturn, allowed, curve}` — por nó; respeita relações `restriction=*`. É o que o overlay TM:PE mostra/edita e o que a simulação usará.
- `Signal {id, nodeId, phases[{greens: connectionIds[], green, yellow, allRed}]}` — padrão: 2 fases por eixo.
- IDs numéricos, arrays/`Map`, geometria em typed arrays.

## Roadmap
- **Fase 1 (atual)**: itens 1–8 — import, grafo, marcações, nomes, nós, overlay TM:PE, camada de semáforos.
- **Fase 2**: editor — nº de faixas, setas por faixa, proibir/permitir conexões no overlay, criar/excluir vias, adicionar/remover/configurar semáforos, fluxo de entrada (OD).
- **Fase 3**: simulação de veículos (IDM + MOBIL, troca de faixa, gap acceptance, prioridade em rotatória) no core WASM em worker, passo fixo; render por instancing.
- **Fase 4**: métricas e comparação de cenários (tempo de viagem, filas, atraso por cruzamento); backend para compartilhar cenários.

## Verificação (fase 1)
- `npm run dev`, importar `.osm` (export do openstreetmap.org, bairro de SP com semáforos e rotatória) e `.pbf` recortado (Geofabrik/BBBike).
- Conferir marcações por sentido, nomes, nós, semáforos; clicar cruzamento → setas + curvas tracejadas; restrictions respeitadas.
- `cargo test` no core (projeção, split, faixas/conexões, restrictions, round-trip JSON); `vitest` na ponte TS.
- Metas: 60 fps em pan/zoom e import < 3 s com ~50k nós.


---

## Estado atual (fase 1 implementada)

### Como rodar
```bash
npm install
npm run build:core     # Rust -> WASM (core/pkg), requer wasm-pack
npm run dev            # http://localhost:5173  (botão "Exemplo" abre samples/sample.osm)
npm test               # cargo test do núcleo (8 testes)
npm run sample         # regenera samples/sample.osm e sample.pbf (sintéticos, sem download)
npm run build          # produção (build:core + tsc + vite)
```

### Entregue (itens do pedido)
1. Grafo a partir do OSM: `core/src/net.rs` (ways quebradas em nós de cruzamento/semáforo/travessia, faixas por `lanes`, `lanes:forward/backward`, `oneway`, rotatória).
   - Níveis (`layer`, `bridge`, `tunnel`): nó que o OSM compartilha por erro entre vias de níveis diferentes que *passam* por ele (miolo das duas — ex.: viaduto da BR-101 sobre o Girador da UFPE) é duplicado por nível em `osm.rs::separate_levels`; cópias ganham id `id + ((nível+64) << 40)`. Transição na ponta de uma via (rampa → ponte) segue conectada. Vias com nível > 0 vão para a malha `hi` do ladrilho e são desenhadas acima do térreo.
2. Botão **Importar mapa** (`.osm`, `.pbf`; também arrastar-e-soltar; `.json` aplica cenário). Detecção do formato pelo conteúdo. PBF com zlib validado.
3. Camada de semáforos: toggle, relógio animado (pausar/velocidade), edição de verde/amarelo/vermelho-geral por fase (`SignalPanel`), restaurar padrão.
4. Sinalização de solo (`core/src/render.rs`): amarelo duplo/tracejado no eixo, branco tracejado entre faixas, linhas de borda em vias principais, faixa de pedestre (zebra) em nós com semáforo/travessia, linha de retenção, faixa de ônibus em vermelho.
5. Nomes de ruas (`LabelLayer`): **DOM sobre o canvas** (CSS transform), anti-colisão em tela, rotação ao longo da via, tamanho proporcional à largura. Antes era BitmapText/Text do Pixi, trocado porque texturas de texto geradas durante o zoom saíam corrompidas (letras trocadas, caixas brancas, trechos sem asfalto) de forma intermitente.
6. Nós visíveis: laranja = cruzamento (grau >= 3), verde = ponta/trecho, pontos de forma (zoom alto, toggle).
7. Clique em cruzamento -> overlay estilo TM:PE (`TurnOverlay`): curvas Bézier tracejadas verdes, conexões proibidas em vermelho, setas por faixa de entrada, pontos de entrada/saída; painel `Inspector` lista faixas e setas. Respeita `turn:lanes` e relações `restriction` (no_*/only_*).
8. Semáforos do OSM (`highway=traffic_signals`) com fases padrão por eixo (agrupadas por ângulo).

### Desvios do plano original (decididos na implementação)
- Sem `rstar`/`spatial.rs`: picking de nó é varredura linear em TS (cruzamentos selecionáveis), suficiente para dezenas de milhares de nós.
- Sem culling por chunks: malhas estáticas únicas por camada (asfalto, ônibus, branco, amarelo), recorte pela GPU; LOD por zoom liga/desliga camadas. Medido: 22,8 mil nós / 543 mil triângulos a ~59 fps.
- Pontos de nó são meshes em unidades do mundo (sem custo por frame); overlay/halo/hover usam `Graphics` com tamanho constante em pixels (redesenho só do nó selecionado).
- Render sob demanda (`dirty` flag), sem laço contínuo quando parado.
- Persistência: IndexedDB guarda o arquivo importado + edições de semáforo (por id OSM do nó); "Exportar cenário" gera JSON só com as edições.
- Sem testes `vitest` ainda (ponte TS); cobertura está nos 8 testes Rust.

### Medidas
- Mapa sintético 17 MB (158 mil nós OSM, 22,8 mil nós de grafo, 90 mil faixas, 270 mil conexões): núcleo nativo 470 ms; no navegador import total ~1,1 s (WASM 681 ms).

### Limitações conhecidas / próximos passos imediatos
- Estacionamento, ciclovias e calçadas não são desenhados; vias de serviço (`highway=service`: acessos, estacionamentos, vielas) são ignoradas.
- Restrições com `via` do tipo way não são tratadas (só via = nó). Direção das restrições vale por way de origem (assume way partido no nó via, como manda o OSM).
- Faixas de ônibus não restringem conexões ainda (fase 3).
- Largura de faixa fixa por classe de via (2,7–3,6 m); `width=*` do OSM não usado.
- Fase 2 deve mover `signals` para o núcleo (hoje a edição de tempos vive no TS/store) e adicionar edição de conexões (alternar `allowed` no overlay), nº de faixas, criação de vias.
- Dado real de teste: ainda não foi importado um recorte real do OSM (apenas sintético). Validar com um .osm/.pbf de bairro brasileiro.

### Lições (bug de zoom, 2026-10-16)
- Evitar texto no WebGL do Pixi com muitos rótulos criados durante zoom; usar DOM para rótulos.
- O laço de render (`MapView.loop`) captura exceções por quadro para nunca parar de re-agendar.
- Dados de teste real: `~/Downloads/map(2).osm` (Recife, 548 nós de grafo, 43 semáforos) — usar para validar mudanças visuais.

## Fase 2 — andamento

### Feito: conector de faixas estilo TM:PE (2026-10-16)
- Núcleo gera, além das conexões padrão, **todas as candidatas** entrada->saída do nó com estado `CONN_ABSENT` (`core/src/conn.rs`). Estados em `connU32[c*5+4]`: 1 ligada, 0 proibida por restrição OSM (vermelho tracejado), 2 ausente (invisível até ser ligada). Constantes em `net.rs` e `model/types.ts`.
- Overlay (`TurnOverlay.ts`): origens = pontos **grandes e coloridos** (paleta por faixa, contorno branco); destinos = pontos **pequenos**; curva de cada conexão na cor da origem. Origem ativa realça suas conexões e esmaece as demais.
- Interação (`MapView.ts`): com um cruzamento selecionado, **arrastar de uma origem até um destino** liga a conversão; arrastar o mesmo par de novo remove. Prévia branca durante o arrasto; destino sob o cursor ganha anel. Clique numa origem a deixa ativa; Esc ou clique no vazio solta. Clique numa curva remove; setas do painel ligam/removem em grupo. "Restaurar nó" desfaz.
- Persistência: diferença contra o estado original, chave `osmDoNó:faixaOrigem:faixaDestino` -> estado, em IndexedDB e no JSON de "Exportar cenário" (`connections`). Ids de faixa são determinísticos para o mesmo arquivo; o cenário só vale para o mesmo mapa.
- Custo: candidatas elevam as conexões (mapa sintético grande: 270 mil -> 361 mil; import nativo ~510 ms).
- A flag de estado ainda vive no TS; quando a simulação (fase 3) entrar, o cenário precisa ir ao núcleo.

### Feito: edição de faixas por trecho (2026-10-16)
- Modo **Faixas** (alternador na barra): clique numa via seleciona o **trecho** (segmento entre cruzamentos); realce verde com chevrons de sentido (→ = do início ao fim do desenho).
- Painel (`SegmentPanel`): mão única, nº de faixas por sentido (1–8, estilo "stepper"), largura da faixa (2,4–4,5 m), faixa de ônibus por faixa, inverter sentido, restaurar. Escopo: "Só este trecho" ou "Toda a via" (todos os trechos do mesmo way OSM).
- Arquitetura: tudo derivado vive no núcleo. `Network` (Rust) guarda o OSM bruto e `SegEdit`s; `apply_edits(json)` reconstrói grafo, faixas, conexões, semáforos e malhas (`core/src/lib.rs`, `net.rs`). O worker devolve os buffers novos; `MapView.updateNetwork` troca a cena mantendo câmera e seleção.
- Chave estável do trecho: `way:nóOsmInicial:nóOsmFinal` na orientação original (`SegKey`). Edições de trecho em `segRecord` (store.ts), IndexedDB (`seg-edits`) e `segments` no JSON de cenário.
- **Edições de conversão passaram a usar chaves estáveis** (`nóOsm|way:de:para.dir.idx>...`, IDB `conn-edits-v2`, `connFormat: 2`), por isso sobrevivem à renumeração de faixas; `connRecord` é a autoridade e é reaplicado após cada reconstrução. Conversões que apontam para faixas que não existem mais são descartadas.
- **Bifurcação em Y** (`conn.rs::lane_group`): quando duas ou mais saídas têm a mesma manobra (ex.: dois ramos a < 30° da via de chegada, ambos "em frente"), as faixas de entrada que fazem a manobra são divididas em grupos contíguos, da esquerda para a direita na ordem angular dos ramos (faixa do meio compartilhada se a divisão não é exata; com menos faixas que ramos, cada faixa leva a todos). Antes toda faixa ligava a todos os ramos, e a faixa mais à esquerda cruzava para o ramo da direita (147 de 148 forks do Recife).
- Ao mudar o nº de faixas, as conversões padrão do cruzamento vizinho são recalculadas (as conversões editadas que ainda existem são mantidas).
- Custo: reconstrução total a cada edição (debounce 90 ms). Mapa pequeno: poucos ms; mapa de 17 MB: ~0,5 s + transferência. **Otimização futura:** reconstrução incremental só da vizinhança do trecho.
- Limites: máscaras `turn:lanes` do OSM são descartadas se o nº de faixas do trecho muda; inverter sentido em via de mão dupla troca os sentidos e as faixas.

### Feito: adicionar, remover e configurar semáforos (2026-10-16)
- **Adicionar/remover**: no modo Conversões, com um cruzamento (3+ ramos) selecionado, o painel mostra "Adicionar semáforo" / "Remover semáforo". Serve para semáforos do OSM e para os adicionados. Muda a geometria (faixa de pedestre, marcadores), então vai ao núcleo: `Edits.sigs` (`SigEdit {node(osm), enabled, offset, phases?}`) em `core/src/net.rs`; `Node.signal` passa a refletir a edição; `conn::build_signals(net, edits)`.
- **Configurar** (painel Semáforos, editor por semáforo): tempos verde/amarelo/vermelho-geral por fase, **defasagem** do ciclo (onda verde), **adicionar/remover fases** e **quem recebe verde em cada fase** (botões numerados coloridos por aproximação, com seta de direção e "vindo do …"). Com um semáforo selecionado, os marcadores no mapa ganham um anel na cor da fase.
- Edições de fase/tempo são **locais** (sem reconstruir a rede): `editSignalLocal` no store atualiza `signals`, o desenho e o `sigRecord`; ao reconstruir, o núcleo reaplica as fases do `SigEdit` (aproximação identificada por chave estável `way:de:para:lado`, `approach_key`). Aproximação não listada em nenhuma fase ganha fase própria (todo ramo é sempre atendido). Fase vazia é permitida (aviso na UI).
- Payload de reconstrução: `{"segments":[SegEdit], "signals":[SigEdit]}` (`apply_edits`; lista simples de SegEdit ainda aceita). Persistência: IDB `sig-config` e `signalConfigs` no JSON de cenário. O formato antigo de tempos por nó (`signal-edits`) foi descartado.
- Restaurar: por semáforo (volta ao padrão do OSM, ou remove se foi adicionado) e "Restaurar todos".
- Limites: ciclo é de tempo fixo (sem detecção/atuado); sem fase de pedestres separada; sem conflito/semáforo-amarelo piscante; só em nós de grau >= 3.

### Feito: criar e apagar vias, estilo Cities: Skylines (2026-10-16)
- Ferramentas na barra: **Conversões | Faixas | Construir | Demolir**. Desfazer (Ctrl+Z / botão) cobre construir e demolir.
- **Construir** (`BuildPanel`, `MapView`): escolhe o tipo de via (`model/presets.ts`: rua local, coletora, avenida 2+2/3+3, mão única, via expressa, viela; cada um vira classe OSM + faixas), modo **Reta** ou **Curva** (Bézier quadrática: 1º clique início, 2º curvatura, 3º fim; depois continua suave). Clique a clique o traçado é confirmado e **continua da última ponta** (cadeia); Esc/botão direito encerra. Prévia com a largura real da via, rótulo de comprimento e dica ("conectar", "dividir a via", "curva muito fechada"; curva > 100° recusada; trecho < 6 m recusado).
- **Encaixe**: anel verde = nó existente (14 px); anel amarelo = corpo de uma via (divide a via e cria o cruzamento); senão ponto livre. **Cruzamentos automáticos** onde a via nova atravessa outra, sem clicar.
- **Demolir**: passar o mouse realça o trecho (entre dois nós) em vermelho; clique remove. Funciona em vias do mapa e criadas.
- Núcleo (`core/src/net.rs`): `Edits.roads: Vec<NewRoad>` (id, classe, nome, mão, faixas, pontos em **metros locais**; `node`/`way` indicam encaixe) e `Edits.removed: HashSet<SegKey>`. A projeção usa só as vias do OSM, então as coordenadas locais são estáveis. Nós criados pelo editor têm **id negativo determinístico** a partir da posição (`coord_id`, resolução 10 cm); isso faz pontos coincidentes se unirem. `insert_on` divide vias existentes; `seg_cross` acha cruzamentos. A via nova vira um `W` como as do OSM (tags sintéticas via `road_tags`), então faixas, conversões, semáforos e Faixas-mode funcionam nela.
- Payload de reconstrução: `{"segments","signals","roads","removed"}`. Persistência: IDB `new-roads`, `removed-segs`; `roads`/`removed` no JSON de cenário. O histórico de desfazer é reconstruído a partir deles ao recarregar.
- Limites: demolição é por chave de trecho (way:de:para) — se uma via nova depois dividir esse trecho, a demolição antiga deixa de casar; rotatórias/ilhas não têm ferramenta própria; sem ajuste de elevação (túneis/viadutos) nem snap de ângulo/grade; vias novas ficam em metros locais do mapa em uso (cenário só vale para o mesmo mapa).

## Fase 3 — andamento

### M0 — medições (mapa sintético de 17 MB: 22,8 mil nós, 45 mil trechos, 90 mil faixas)
Nativo (`PERF_OSM=... cargo test --release perf_stages -- --ignored --nocapture`):
| estágio | antes | depois |
|---|---|---|
| parse OSM | 180 ms | 180 ms (só na importação) |
| grafo+faixas (`Net::build`) | 124 ms | ~70 ms (cache do que só depende do OSM) |
| conexões (360 mil) | 68 ms | **0** (sob demanda por nó) |
| malhas (543 mil tri) | 121 ms | **só ladrilhos sujos** (diff por hash) |
| `set_edits` total | 304 ms | ~110 ms |
No navegador, editar faixas: 350–1000 ms → **~210 ms incluindo debounce** (~120 ms de trabalho). Meta de 100 ms **ainda não** batida: o que sobra é o `Net::build` completo (segmentos 35 ms, recuos 12, ordenação de pontas 7, faixas 7) + cópia dos arrays de rede. **M2b (grafo incremental com ids estáveis) fica pendente** e não bloqueia a simulação (editar durante a simulação reinicia a simulação). **Atualização (2026-11-02, versão 2):** edições só de perfil de trechos existentes (faixas, largura, ônibus, mão única) usam o caminho rápido `Net::update_segs` + `render::update_tiles_partial` (mesmos trechos e nós; refaz perfil, recuos dos nós vizinhos, numeração das faixas, semáforos e os ladrilhos afetados), escolhido em `lib.rs::seg_only_changes`; o resto segue pela reconstrução completa. Recife: clique → mapa ~95 ms (worker ~39 ms). Testes `fast_segment_edits_match_full_rebuild` / `fast_segment_edits_recife`.

### M1 — zonas e demanda (feito)
- Núcleo `core/src/demand.rs`: `gravity()` (T_ij = O_i·A_j·f(t_ij)/Σ, f = exp(-β·t) com t em minutos, células fixadas pelo usuário, intrazona opcional), `resolve()` (nós/km de via por zona, centróide, geração na hora, avisos), `profile_at()` com interpolação 23→0. Tempo entre zonas: reta × 1,3 a 30 km/h na prévia da UI; na simulação, tempo livre da árvore por faixa da zona de destino (`zone_minutes`, cópia `zone_free`; antes havia um roteador por trecho só para isso, removido na versão 2).
- UI: ferramenta **Zonas** (polígono por cliques; Enter/duplo clique/clique no 1º ponto fecha; arrastar vértices; botão direito remove vértice ou cancela), `ZonePanel` (nome, geração no pico, atração, perfil horário com gráfico, cor, hora do dia, β, intrazona, % ônibus, semente, **matriz OD editável** com células fixadas em laranja). Persistência IDB `demand` e no cenário (`demand`).
- Linhas de ônibus: **ainda não** (entram com a simulação).

### M2a — incremental (feito)
- **Conexões sob demanda**: `conn::node_conns` gera as conexões de um nó (padrão, candidatas, restrições OSM e edições do usuário); a UI pede por nó (`fetchNodeConns`) e `Net.conns` só existe para testes/simulação (`ensure_conns`). As edições de conversão agora também vão ao núcleo (`connections` no payload, `set_conn_edits` sem reconstrução).
- **Malhas em ladrilhos de 1 km** (`render.rs`: `TileSet`, `update_tiles`): assinatura (hash) por trecho e por nó; só os ladrilhos cujo conteúdo mudou são regenerados e enviados (`tiles_index/pos/idx`, delta acumulado até `clear_delta`). Teste de equivalência: incremental == reconstrução completa após uma sequência de edições (faixas, via nova, semáforo, demolição).
- `BaseCache` (`net.rs`): vias aceitas, projeção, atributos, nós de quebra do OSM calculados uma vez.

### M3 — simulação (feito, v1)
- `core/src/sim/`: `route.rs` (grafo de trechos direcionados com transições = conversões ligadas; **Dijkstra reverso por zona-destino** → `próximo trecho`; penalidades de conversão/semáforo; velocidade livre por classe/`maxspeed`) e `mod.rs` (veículos em `VehHot` e `VehExt` e arestas em `EdgeHot`, registros de 64 bytes em `hot.rs`, + SoA para o resto; arestas = faixas + conversões; **IDM**; troca de faixa obrigatória (rota) e discricionária simples; **semáforo** com amarelo/dilema de parada e esquerda permissiva; **preferência** (via principal > secundária, rotatória, regra da direita) por **aceitação de brecha** usando conflitos entre curvas Bézier (calculados sob demanda por conversão); **keep-clear**; convergências "quem chega primeiro entra"; geração de viagens Poisson por par de zonas com a matriz gravitacional **roteada** (recalculada a cada 10 min simulados com o perfil horário); filas de entrada; PRNG com semente (determinístico); passo fixo de 0,2 s).
- Estado da simulação vive no worker (`Network.sim`); editar a rede **encerra** a simulação. API WASM: `sim_init/step/snapshot/stats/stop`; o worker avança em fatias de ~10 ms e envia quadros a ≤30 Hz (`sim`), estatísticas a 1 Hz.
- UI: `SimPanel` (iniciar/pausar/parar, 1×–30×, relógio, na rede/gerados/concluídos/fila/viagem média, legenda) e `VehicleLayer` (5 malhas por faixa de velocidade: parado/lento/médio/livre/ônibus; retângulos orientados ampliados em zoom baixo).
- Testes: geração e conclusão de viagens, **nenhum veículo sobrepõe outro** (15 min), **nenhum avanço de sinal vermelho**, conservação (gerados = concluídos + perdidos + vivos), **determinismo** por semente, estresse (8 mil veíc./h na rede de exemplo: folga mínima 0,3 m, 0 perdidos).
- **Desempenho** (mapa sintético de 22,8 mil nós): nativo 4,8 ms/passo com 16 mil veículos (≈0,29 µs/veículo/passo); **no navegador (WASM) a 10× a simulação acompanhou com 11 mil veículos e chegou a 9,2× com 28 mil**; desenho ~43 fps com 30 mil veículos na tela. Extrapolação para 50 mil: ~35 ms/passo em WASM ⇒ ~5× em tempo real. O portão de multi-thread (SharedArrayBuffer) **não** foi acionado.
- Pendências do M3: linhas de ônibus com paradas (hoje ônibus = % do fluxo, sem paradas); re-roteamento por congestionamento (rotas seguem o tempo livre); ~~interpolação visual entre quadros; geometria instanciada~~ (feito, ver abaixo).

### M4 — análise (feito, v1)
- **Métricas no núcleo** (`sim/metrics.rs`): por trecho direcionado e balde de 60 s (ocupação, velocidade média, fração parada, entradas), janela de 5 s com média exponencial para o calor em tempo real, histórico de razão de velocidade por minuto (replay), atraso e fila máxima por cruzamento, matriz OD de tempo/atraso, série global por minuto e `report()` (JSON).
- **Armadilha corrigida (importante para comparar execuções)**: o tempo médio só das viagens *concluídas* "melhora" quando um gargalo impede a maioria de concluir. O relatório inclui **atraso total incluindo veículos ainda na rede e na fila de entrada** (`totalDelayAllVehH`, `meanDelayAll`), vazão e velocidade média. Teste `sim_ab_bottleneck_makes_things_worse`.
- **Mapa de calor** (`HeatLayer.ts`): fita por trecho direcionado (metade da pista daquele sentido, sem os recuos), 5 níveis de cor; modos **Velocidade** e **Filas**; geometria única com só os índices trocados a 1 Hz; **replay** por minuto (clicar nos gráficos ou no controle); funciona a 30× com a simulação rodando.
- **Gráficos** (`Charts.tsx`, SVG): veículos na rede, velocidade média, concluídos/min, fila de entrada.
- **Cenários A/B: removidos na versão 2** (2026-10-31, `docs/VERSAO_2.md`, fase 1). Saíram o painel, a execução headless no worker (`runBench`), os resultados em IDB (`scenarios`, apagada na carga por `dropLegacyScenarios`), o mapa de diferença B − A e os exports WASM `sim_report`/`sim_run_ratio`. `Sim::report`/`run_ratio` seguem no núcleo, usados pelos testes (ex.: `sim_ab_bottleneck_makes_things_worse`, `recife_behavior`). Exportar/Importar cenário `.json` (edições) continua.
- Cenários só valem para o mapa importado (limpos a cada nova importação).
- Pendências: calor 3D/instanciado.

### Próximas peças
fluxo de entrada (OD); reconstrução incremental (hoje reconstrói tudo a cada edição); fase 3 (simulação).

## Seleção de veículo e correção de conversão à esquerda
- Clique num veículo (qualquer modo, camada Veículos ligada) mostra a rota restante até a zona de destino (`Sim::track`, `sim_track` no WASM, atualizada a ~4 Hz pelo worker) e o destino; painel na SimPanel. Snapshot de veículos agora tem stride 7 (último campo = id).
- Correção: em cruzamento semaforizado, aproximações concorrentes com sinal vermelho não entram mais na checagem de brecha da esquerda permissiva (antes uma fila parada no vermelho transversal travava quem virava à esquerda).
- Anti-impasse em `may_enter` (sim/mod.rs): fila justa por faixa de saída (quem espera há mais tempo passa; empate por id), veículo parado na linha deixa de arbitrar a brecha de quem espera >25 s, keep-clear relaxa gradualmente após 30 s parado, e aproximação em vermelho não conta na brecha da esquerda. Diagnóstico: `Sim::stuck_report` + teste `sim_stuck_diag` (`--ignored`); `REASON` (thread_local) indica o motivo do bloqueio. Mesmo cenário de teste: concluídos em 10 min 327 → 510.
- Rota do veículo: lane_pts usa o sinal de `off` conforme o sentido (dir 1 invertido); JSON de `sim_track` inclui `id` para descartar respostas antigas.

## Semáforo fora de cruzamento
- Modo **Semáforo** (Toolbar): clique no corpo de uma via grava uma "via" especial `hw:"mark"` com 1 ponto `{x,y,way}` em `roadRecord` (persiste, entra em cenários e no desfazer como qualquer via). No núcleo (`net.rs`, após as vias novas) o ponto vira nó via `insert_on`, o trecho é dividido e o nó nasce com semáforo; padrão de 2 fases (trânsito 30/3/2 s + fase vazia de 12 s para pedestres, em `build_signals`). Remover o semáforo apaga o ponto. Teste: `signal_can_be_placed_mid_block`.

## Faixa errada / infração (Recife)
- Veículo sem conversão legal para a rota na sua faixa e que não consegue trocar de faixa (fila, trecho curto) espera 8 s e então usa a conversão de uma faixa vizinha do mesmo trecho (`take_illegal_conn`; conta em `illegalMoves`, mostrado no painel como "Manobras irregulares"). Sem caminho nenhum por 90 s: desiste (`lost`).
- Entradas de zona só nascem em faixas ≥ 15 m com caminho até o destino (antes nasciam em tocos de 4 m e furavam o vermelho).
- Faixa de destino curta (< 30 m) que termina em semáforo fechado vira retenção virtual também para quem ainda está na faixa anterior (`leader`).
- Teste de diagnóstico no mapa real: `PERF_OSM=~/Downloads/map(2).osm cargo test --release recife_stuck -- --ignored --nocapture` (parados > 120 s: 27 → 0; furos de vermelho: 195 → 0; concluídos em 15 min: 332 → 406).

## Roteamento por faixa (substitui o por trecho no veículo)
- `route.rs::LaneRouter`: grafo com um nó por faixa; arestas = conversões ligadas (custo = penalidade de manobra + tempo da faixa) e trocas entre faixas vizinhas (custo 4/8/20/45 s conforme o comprimento do trecho: em trecho curto não há espaço, então o planejamento escolhe a faixa antes). Dijkstra reverso por zona → `lane_dist[zona][faixa]`. O roteamento por trecho (`dists`) continua para matriz OD, tempo livre e atraso.
- Veículo: `choose_conn` escolhe a conversão da faixa atual de menor custo (se a faixa só dobra à direita, ele dá a volta); `consider_lane_change` troca de faixa quando outra faixa (custo + troca) é ≥ 2 s melhor; carros ignoram faixas de ônibus.
- Infração opcional: parâmetro `illegalPct` (% de motoristas "infratores", padrão 0; campo "Ignoram a sinalização" no painel de zonas). Infrator (ou qualquer um após 45 s parado) usa a conversão de faixa vizinha se economiza > 20 s ou se não há caminho legal. Conta em `illegalMoves`.
- Mitigações: tempo de viagem > max(3×livre, 15 min) vira infrator; > max(6×livre, 30 min) ou 90 s sem saída desiste (`lost`); entradas só em faixas com caminho até o destino.
- Medido no Recife (3 zonas, 15 min): parados > 120 s: 0; manobras irregulares: 0 (sem infração configurada); concluídos 406 → 425; passo ~0,25 ms com 4 mil veículos.

## Destino aleatório dentro da zona
- **Destino fixo por veículo**: ao nascer, cada veículo sorteia um nó qualquer da zona de destino (`pick_target`, uniforme entre os nós onde chega alguma faixa interna da zona) e é esse o ponto até o fim da viagem (`tgt`, nunca muda). Roteamento em duas fases, para não guardar uma árvore do mapa inteiro por ponto: (1) fora da zona vale `zone_dist` (uma árvore por faixa até o primeiro nó da zona, `route.rs::LaneRouter::tree`); (2) dentro da zona vale o `Target.local` do ponto sorteado, uma árvore só com as faixas internas da zona (`tree_local`, criada na primeira vez que o ponto é sorteado; ~centenas de floats). `stay_cost` prefere sempre a conversão que segue por dentro da zona até o ponto; sem caminho por dentro, o veículo sai no próximo nó da zona. `dist` (tempo livre/atraso) = local dentro da zona; fora, `zone_dist` + média interna do ponto. Pontos que alcançam < 30 % das faixas internas são evitados; teto `LOCAL_BUDGET` de floats nas árvores locais (passado dele só se reaproveitam pontos já criados). Antes, em mapas grandes (Recife: 84 k faixas × 253 zonas) o orçamento dava 1 nó por zona e todos iam ao mesmo ponto. Medido com 256 zonas em grade no Recife: ~4 mil destinos distintos em 15 min.
- Medido no Recife (3 zonas, 15 min): concluídos 314 (antes 425, as viagens ficaram mais longas por entrarem na zona), parados > 120 s: 0, infrações de segurança 49 (espera > 45 s sem saída legal).
- Custo de troca de faixa reajustado (`lane_change_cost`: 4/10/35/90/200 s para ≥150/≥80/≥40/≥20/<20 m): o plano passa a entrar na faixa certa pela conversão anterior em vez de contar com trocas que não cabem em fila. Manobras irregulares com infração desligada no Recife (15 min): 517 → 49 → 6.

## Cruzamento sem semáforo: menos espera + ferramentas de depuração
- `may_enter`: saída ocupada considera quem já anda na faixa de saída (posição projetada); carro parado há > 3 s na linha da via transversal não segura mais quem espera > 6 s (era 8/25 s); brecha reduzida após 10 s (era 25). Amostras de "parado > 3 s na frente" no Recife (10 min): 5433 → 2025; concluídos em 15 min 314 → 388.
- Nascimento: faixa de origem sorteada proporcionalmente ao comprimento (`gate_cum`) e, em faixas ≥ 45 m, em ponto qualquer ao longo da faixa (com folga para líder/seguidor), não só logo após o cruzamento.
- Depuração: clicar num veículo mostra o estado completo (`Sim::explain` → `VehicleInfo`): viagem, rua/faixa, velocidades, aceleração, tempo parado, líder, próxima manobra, sinal, "pode entrar?" com o motivo e o veículo que bloqueia (`BLOCKER`, linha laranja no mapa), custo por faixa até o destino, atraso. Ferramentas: seguir (câmera), copiar JSON, avançar +0,2/1/5/30 s com a simulação pausada, lista "Parados há mais tempo (gargalos)" (`sim_stuck`), clique em #id para saltar ao líder/bloqueador. Testes de diagnóstico no mapa real: `recife_wait_reasons`, `recife_blockers` (`--ignored`).

## Placas de preferência por ramo (estilo TM:PE)
- Com um cruzamento sem semáforo (3+ ramos) selecionado no modo Conversões, cada ramo com faixa de entrada ganha uma placa redonda (DOM, `engine/SignLayer.ts`); clicar abre: **Automático (A)**, **Via preferencial** (losango), **Dê a preferência** (triângulo), **Pare** (octógono). Em "A" vale a hierarquia da via (classe/rotatória).
- Chave estável: `nóOsm|approach_key` -> nível 1..3 (`Edits.prios`, `priorities` no payload de reconstrução, `set_prio_edits` sem reconstruir, IDB `prio-edits`, `priorities` no JSON de cenário). `node_approaches_json(node)` lista os ramos (posição, direção, nome, nível, `auto`).
- Simulação (`Sim::new`, via `SimInit.prios`): preferencial → `rank -1` (vence tudo); dê a preferência/pare → `rank 100` (cede a qualquer outro). **Pare** exige parada total (≥1,5 s, a ≤5 m da linha) antes de avaliar a brecha (`stop_ok`, motivo 10). Ignorado onde há semáforo.
- Limites: vale a partir da próxima simulação (editar com a sim rodando não a reinicia nem altera); as placas só aparecem com o nó selecionado; o roteamento ainda não penaliza o tempo de parada.
- Testes: `priority_signs_list_approaches_and_apply_to_the_sim`, `priority_signs_survive_rebuild_payload`.

### Veículos: quadros a 15 Hz com instancing e interpolação na GPU (2026-10-17)
- `Sim::snapshot` devolve um quadro **indexado pelo slot** (id do veículo = posição): 7 floats por slot desde a versão 2, fase 7 (`SNAP_STRIDE`), `[x, y, dx, dy, velocidade, comprimento, tipo]` da frente do veículo (tipo `KIND_CAR` 0, `KIND_BUS` 1, `KIND_MOTO` 2; slot livre = zeros). Antes eram 6, com comprimento negativo para ônibus. Direção em vetor (sem `atan2`). 50 mil veículos: 5,9 ms nativo (antes 9 ms), 1,2 MB.
- O worker envia no máximo 15 quadros/s (`SIM_FRAME_MS`) e só o próximo depois do `simAck` da UI (controle de vazão; sem ack em 1 s volta a enviar).
- `VehicleLayer`: um `Mesh` instanciado (shader próprio, `GlProgram`), dois buffers da GPU com os dois últimos quadros; o vertex shader interpola posição e direção (uniform `uT`), calcula o tamanho mínimo na tela (`uZoom`) e a cor por faixa de velocidade. Sem quadro anterior, ou com salto > 100 m (slot reaproveitado), o veículo não interpola. `MapView.frame()` avança `uT` a cada quadro de tela; "seguir" e o realce da rota usam a posição interpolada (`find`), e o clique (`pick`) também.
- Medido (Chromium, 50 mil veículos sintéticos): `set` 0,2–0,3 ms de CPU (antes 5,7–8,4 ms com 20 mil); render total 4–8 ms.


## Zonas da Pesquisa OD 2018 (Recife) — 2026-10-17
- Dados: `scripts/od_recife/gerar_od.py` gera, além dos CSVs em `data/od_recife/`, o `public/data/od2018_zonas.json`. Ele traz as 253 zonas de tráfego (lon/lat, simplificadas a 15 m) e 24 matrizes de **carro dirigindo** (trabalho + educação), em veíc./h por hora de partida. O balde h cobre as partidas em [h−0,5; h+0,5), com média de dia útil ajustada pela frequência semanal. Premissas e limitações estão em `data/od_recife/metadados_e_limitacoes.md`.
- Projeção: o núcleo expõe a origem da projeção em `meta.geo = [lat_c, lon_c, kx]` (`Net::geo`, vinda de `BaseCache`). As coordenadas locais são x = (lon − lon_c)·kx e y = −(lat − lat_c)·111319,49.
- Importação (`model/odImport.ts`, botão "Importar zonas da Pesquisa OD 2018" no painel de zonas):
  - ficam as zonas com ≥ 3 nós da rede dentro do polígono, recortadas à caixa da rede;
  - as demais são incorporadas à zona mantida de centróide mais próximo (o tráfego de fora entra pela borda);
  - substitui as zonas atuais.
  - `applyOdImport` calcula, para a escala e a opção intrazona:
    - o perfil horário próprio de cada zona (`Zone.profileValues`);
    - a geração (pico × escala);
    - a atração;
    - as células fixadas da hora atual (interpoladas entre horas, igual a `profile_at`).
  - Sem "intrazona", as células i>i saem da matriz e do perfil.
- Simulação: `SimParams.odHourly` (24 mapas) substitui `odManual` e acompanha o relógio (`Sim::od_at`, interpolado; a matriz é recalculada a cada 10 min simulados).
- Estado: `odImport` (nome, escala, horas, zonas incorporadas) é persistido na demanda (IDB e JSON de cenário). "Desligar matriz" mantém as zonas e volta ao gravitacional. Editar uma célula à mão vale até a próxima mudança de hora, escala ou intrazona.
- Medido no `mapa-recife-novo.osm`:
  - 128 zonas no mapa, 125 incorporadas;
  - 7h: 50,6 mil veíc./h com escala 100%;
  - com 15% às 7h: ~1,3 mil veículos ativos estáveis, 30× o tempo real, 16 desistências em 1.060 concluídos;
  - a tabela OD só aparece com ≤ 20 zonas.

## Entradas e saídas para as cidades vizinhas (OD 2018) — 2026-10-18
- Importador `src/model/gatewayImport.ts`, ligado por `buildOdImport(src, data, { gateways: true })`. Opção "Entradas e saídas para as cidades vizinhas…" no painel de zonas, ligada por padrão; desligada, volta o modo antigo (zona de fora incorporada à zona de borda mais próxima).
- **Zonas que ficam no mapa**: ≥ 3 nós e ≥ 50 % da área dentro da pegada da rede (células de 250 m com nó, com fechamento morfológico de raio 1 km, que preenche matas e campi). As do município principal (o com mais nós) ficam com ≥ 15 % (Várzea, Bairro do Recife). No `mapa-recife-novo.osm`: ficam as 108 do Recife; as 145 restantes são de fora.
- **Portais**: trecho de via `motorway`…`secondary` (sem alças) com um nó dentro de uma zona de fora e o outro fora de todas (lado de dentro com grau ≥ 2). Cruzamentos da mesma via a < 400 m, ou de qualquer via a < 120 m (pistas com nome trocado no OSM), viram um portal só. A zona do portal é o casco de octógonos de 30 m em volta dos nós de fora. Ids a partir de 1001, `Zone.gateway = true`. No Recife são 22: BR-101 (Mário Covas, Recuperação), BR-232 (Luiz Gonzaga), Agamenon, Cruz Cabugá, Cidade de Monteiro, Ponte da Convenção, Luís Correia de Brito (Olinda), Av. Boa Viagem e Visconde de Jequitinhonha (Piedade), Deus é Fiel (São Lourenço), Estrada para Guabiraba (Camaragibe) e outras.
- **Quantos carros**: a matriz horária da OD 2018 (carro dirigindo) é redistribuída. Fora → dentro e dentro → fora usam um logit sobre `capacidade × exp(−(d(origem, portal) + d(portal, destino) − mínimo) / 1,5 km)`, com capacidade = faixas no sentido × peso da classe (expressa 1, arterial 0,8, coletora 0,6). Fatias < 2 % saem. Fora → fora (passagem) vai de portal a portal só se o melhor caminho por dois portais (a ≥ 1,5 km um do outro) não passa de 1,2 × a reta; o resto é descartado (`OdImport.dropped`, viagens/dia). É uma hipótese: a pesquisa não diz por onde a viagem passa. Às 7h, com escala de 100 %: 51,5 mil veíc./h, dos quais 12,9 mil entram, 4,7 mil saem e 0,55 mil atravessam; às 18h, 3,7 mil entram e 9,5 mil saem.
- **Núcleo**: `ZoneIn.gateway`. Zona-portal nasce também em `motorway`/`trunk` (zona comum não) e não recebe o aviso "sem vias dentro da zona". Teste `gateway_zone_spawns_on_expressway`.
- **UI**: marcador amarelo de tamanho fixo no portal; tabela "Divisa às HH:MM" com veíc./h que entram e saem por portal na hora atual (clicar seleciona).
- Medido (nativo, 15 min às 8h, escala 15 %): 24 % dos veículos na rede vêm de um portal e 11 % vão para um. As manobras irregulares subiram de 63 para 473; 431 delas numa faixa de 13 m da **Rua Benfica** (Madalena) cuja única conversão leva à via de ônibus (`busway`). É um defeito da rede que o novo padrão de tráfego expôs, não do portal.
- Limites: só detecta divisa onde há zona da OD do outro lado. Mapa recortado no meio do Recife (sem zona "de fora" na borda) não ganha portais; aí vale o modo antigo.

## Rotas em tempo real e comportamento (2026-10-18) — ver `docs/AUDITORIA_ROTEAMENTO.md`
- **Rotas em tempo real (estilo Waze)** (`SimParams.reroute`, padrão ligado): `Sim::route_step` recalcula as árvores `zone_dist` **em lotes com latência fixa** (versão 2, 2026-10-31): no passo k escolhe as zonas (idade da árvore × √veículos rumo a ela), congela os pesos (`refresh_live_pen`) e instala o lote exatamente no passo k + 15 (`ROUTE_LAG`, 3 s). O ritmo segue o orçamento antigo de 2–6 mil nós de Dijkstra por passo (`ROUTE_BUDGET_MIN/MAX`), convertido em árvores por lote (até 8) ou em um lote a cada tantos passos. No navegador as árvores são calculadas por 1–4 **workers de rotas** (`src/workers/router.worker.ts`, cópia do `LaneRouter` por `to_bytes`/`from_bytes`, `RouterHandle` no WASM; API `sim_init_ext`, `sim_route_take/pen/cm/put/wait`, `sim_init_put`); a simulação espera no passo de instalação se o lote não chegou, e sem workers calcula no próprio passo. O resultado não depende de quem calcula (teste `external_route_trees_match_local`). As árvores iniciais também vão aos workers, em paralelo. Peso de cada faixa = comprimento / velocidade medida no trecho (`Metrics::speed_ratio`, média móvel de ~5 s; sem dado = fluxo livre; piso 5% da livre). Como o veículo escolhe a conversão a cada faixa olhando a árvore atual, o desvio acontece no caminho.
- **% com app** (`appPct`, padrão 60): os demais usam `zone_free`, cópia de fluxo livre em u16 (meio segundo). `t_free` (atraso) sempre usa a cópia livre.
- **Percepção** (`perception`, padrão 0,3): `stay_cost` soma a cada saída um erro determinístico `σ·ruído(motorista, via seguinte)·(penalidade + tempo da faixa seguinte)`; mesmo erro em todas as faixas da via, para não criar trocas de faixa. Perto do nó (< 50 m) o plano só muda por ganho > 30 s.
- **Antecipação de curva**: quem tem conversão escolhida freia antes da linha até `vturn` (`need = (v²−vturn²)/2d`, a partir de 0,6·b) em vez de frear até 9 m/s² dentro do cruzamento. Estatística `harshBrakes` (> 5 m/s², uma por episódio).
- **Desbloqueio** (`reroute_if_stuck`): saída que mais aproxima do destino em linha reta (retorno por último), em vez da primeira da lista.
- Troca de faixa: seta 1 s antes (`blink_to`), sem troca nos últimos 12 m (`LC_SOLID_ZONE`) salvo preso > 6 s (conta em `solidCrossings`, separado de `illegalMoves`), preferência de quem já está na faixa de destino; fusão sem placa = zíper. Bifurcação: `conn.rs::fork_lanes` (faixa da divisa vai aos dois ramos).
- Medido no Recife (`recife_behavior`, 4 zonas, 15 min, média de 3 sementes): sem rotas em tempo real → com 60% app: atraso total 55,2 → 50,2 veíc·h, fila de entrada 351 → 278, concluídos 479 → 485; passo 1,30 → 1,62 ms. Freadas bruscas 21,9 mil → 11,3 mil com a antecipação.
- **Atraso medido por conversão** (passo 3, F): ao entrar numa conversão, o veículo registra quanto passou do tempo de fluxo livre na faixa (`t_due`: fila, semáforo, brecha, lentidão) → média móvel por conversão (`conn_delay`). A cada árvore recalculada, `refresh_live_pen` faz penalidade = manobra (`turn_base`) + atraso medido, que vai perdendo peso para a espera típica (`junction_penalty`: semáforo 14 s, cruzamento 3 s) após 60 s sem amostra (constante de 5 min); o primeiro da fila conta o atraso que já acumulou. Entra só no `LaneRouter` (`set_pen`) — o peso da faixa voltou a ser o de fluxo livre, para não contar a lentidão duas vezes. A conversão imediata em `stay_cost` usa a penalidade fixa (senão a espera do próprio veículo inflava o custo da faixa dele e gerava trocas e infrações); a decisão de infringir compara em fluxo livre. Painel do veículo: `livePen`, `measuredDelay`.
- Medido (Recife, 4 zonas, 15 min, 3 sementes): sem rotas em tempo real → passo 2 (velocidade do trecho) → passo 3 (atraso por conversão): atraso total 55,2 → 50,2 → 39,3 veíc·h; fila de entrada 351 → 278 → 256; concluídos 479 → 485 → 488; passo +0,3 → +0,65 ms. Efeito colateral: cruzamentos de linha contínua ~2,2 mil → ~3,2 mil (quem muda de plano perto do nó e fica na fila da faixa errada) — R6/R8 da auditoria.
- **R8 — troca de faixa com ocupação**: custo de trocar para a faixa `l` × `lc_mul(l)` = 1 + 4·ocupação (veículos × 7 m / comprimento), na árvore (`LaneRouter::change_mul`, atualizado a cada árvore) e na decisão do veículo.
- **R6 — MOBIL** na troca voluntária (`consider_lane_change`): ganho próprio + 0,3 × (ganho do seguidor antigo + do novo) > 0,2 m/s², com viés de 0,3 m/s² para a direita (mais fácil) e contra a esquerda (CTB art. 29); novo seguidor não pode precisar frear > 4 m/s²; não troca para faixa que piora a rota em > 5 s. **Cooperação** na obrigatória: `mand` marca a troca de rota; a cada passo, `wants` lista quem está com seta; o primeiro atrás do ponto de entrada (70% dos motoristas, `COURTESY`) passa a tratá-lo como líder (`courtesy`) e abre o vão. Sem vão à frente, quem troca ajusta a velocidade ao veículo da faixa de destino (até −3 m/s²).
- Medido (Recife, 4 zonas, 15 min, 3 sementes, com rotas em tempo real): linha contínua ~3,2 mil → ~0,75 mil; conversões proibidas 11 → 2; freadas bruscas 12,7 mil → 11,8 mil; atraso total 39,3 → 44,5 veíc·h e fila de entrada 256 → 316 (ceder passagem custa tempo a quem cede — é o objetivo: realismo, não fluidez); passo ~1,7 ms.
- **Conexões padrão mais reais** (`conn.rs`, 2026-10-18):
  - "Em frente" mantém a posição (`target_index`: `t + min(primeira faixa, n_out − m)`): com a faixa da esquerda convertendo, as outras 3 de 4 vão a 1, 2, 3 (antes 0, 2, 3, pulando uma).
  - Sem `turn:lanes`, as faixas da ponta são compartilhadas: esquerda + em frente e direita + em frente, para qualquer nº de faixas. Antes, com 3 ou mais, eram exclusivas de conversão, e a avenida perdia uma faixa de "em frente" a cada cruzamento.
  - Bifurcação por capacidade (`fork_alloc`, substitui `fork_lanes`): o ramo principal (`pick_main`: mesma via por nome ou way, depois mais faixas, depois mais alinhado) fica com todas as faixas que couberem, cada uma na sua posição. Cada ramo lateral pega as faixas da sua ponta, compartilhando no máximo uma; se os ramos juntos têm até `m` faixas, os blocos são exclusivos e proporcionais. Exemplo: avenida de 4 com saída de 1 à direita → as 4 seguem e só a da direita também sai.
  - Convergência (`merge_side`): o ramal que também segue "em frente" para a mesma saída entra pela ponta do seu lado, decidido pela **posição do braço** em relação à principal (não pelo sentido da curva). Quando a saída tem faixas a mais, a principal encosta no lado oposto.
  - Convergência sem faixa sobrando (`merge_room`, 2026-10-21): o ramal usa só as faixas que sobram mais a da borda da principal, que os dois dividem; se ele tem mais faixas que isso, elas se juntam ali. Antes, rua de 2 faixas numa rodovia de 2 (4 → 2) ligava cada faixa da rua a uma da rodovia, e a de dentro da rua **cruzava** a faixa da direita da rodovia para chegar à da esquerda (ex.: Rua Rio Tapado × Rodovia Governador Mário Covas). Muda 59 nós do Recife. Teste `merging_street_lanes_join_the_near_lane_without_crossing`.
  - Teste `straight_connections_never_cross_or_skip_lanes`: 0 cruzamentos e 0 saltos, também no Recife com `PERF_OSM`.
- Medido (Recife, 4 zonas, 15 min, 3 sementes, rotas em tempo real):
  - linha contínua ~745 → ~52;
  - conversões proibidas 2 → 1;
  - atraso total 44,5 → 32,3 veíc·h;
  - concluídos 478 → 522;
  - freadas bruscas 11,8 mil → 13,2 mil (mais convívio nas faixas compartilhadas).
- **Revisão geral das conversões padrão** (2026-10-18, depois de achar erros em vários nós):
  - **Restrições do OSM antes da distribuição** (`node_conns`: `banned(a, b)`, `assign`). As faixas se dividem entre as manobras permitidas: com a direita proibida, as duas faixas viram à esquerda (antes a faixa da direita ficava sem saída). O padrão que existiria sem a restrição é gerado como `CONN_BLOCKED` (tracejado vermelho).
    - Restrição cujo `to` não chega ao nó é ignorada.
    - Restrição com `except=motorcar|motor_vehicle|vehicle` é ignorada.
    - `restriction:motorcar` é lido; aproximação só de ônibus não é afetada.
    - Se todas as saídas forem proibidas, a aproximação faz retorno na própria via (salvo `no_u_turn`).
  - **Corredor exclusivo de ônibus**: `psv|bus=yes|designated` com `motorcar|motor_vehicle|access=no`, ou `*:conditional=no @ …`, vira faixa de ônibus em todas as faixas. O horário não é avaliado. Exemplo: Conde da Boa Vista.
  - **Convergência**: a principal encosta no lado oposto a quem mais entra na saída, seja ramal "em frente" ou conversão. Exemplo: Augusto Rodrigues com Ladário de Sousa, em que a Augusto usa as faixas 1 e 2 e a Ladário a 0 e a 1.
  - **T sem "em frente"**, com 3 ou mais faixas e sem setas: divisão esquerda/direita proporcional às faixas das saídas.
  - **Verificador** `default_connections_are_realistic`: cruzamento entre faixas, faixa sem saída, saída "em frente" sem uso, seta sem manobra e estreitamentos. Com `PERF_OSM` e `AUDIT_SHOW=n` mostra exemplos. Recife: 0 cruzamentos; 2 faixas sem saída, ambas com `no_u_turn` explícito no OSM.
  - **Ferramentas**: `conn_dump` (`NODES=osm1,osm2`: faixas, conversões, bloqueadas e restrições) e `conn_gallery` (`GALLERY=arquivo.html`: galeria SVG de cruzamentos sorteados), ambos `--ignored`.
  - **Pendente**: estreitamento de faixas (442 no Recife, ex.: 4 → 2) junta as faixas em pares. Não há dado de qual faixa termina.
- **Saída pelas divisas (fusão sem fome)** (2026-10-18). Medido com `gateway_entry_flow` (`--ignored`; `PERF_OSM`, `GATE_DIR=out|in`, `GATE_RATE` veíc./h por portal, `STUCK_S`): rumo à BR-232, veículos ficavam 4 a 10 min parados em fusões (motivo 6). A regra "quem chega primeiro ao ponto" nunca deixava entrar quem estava parado diante de um fluxo contínuo. Agora (`may_enter`, ramo de convergência):
  - em movimento, entra quem chega primeiro, com folga de 1 s (`MERGE_GAP`), e a chegada de quem está parado usa a aceleração real (`t_reach`);
  - quem está parado há mais de 2 s ganha a vez de quem ainda pode frear com conforto, se a outra corrente estiver em fila (< 5 m/s, `MERGE_SLOW`): zíper, um a um;
  - em fluxo livre, ganha a vez só depois de 20 s de espera (`MERGE_COURTESY`); antes disso, espera uma brecha;
  - a cortesia vale dos dois lados: quem se aproxima também cede a quem espera há mais tempo na outra corrente.
- Resultado (3.000 veíc./h por portal, saída): parados > 60 s, de vários (até 10 min) para 0; > 30 s: 1. Simulação geral do Recife: atraso total ~31 → ~34 veíc·h, dentro do ruído entre sementes, porque ceder custa tempo a quem cede.
- **Fusão cedendo à via preferencial** (2026-10-21). Quem desemboca de uma via de hierarquia menor numa fusão sem semáforo (rua → rodovia) era tratado como num cruzamento: brecha de 2,2 s depois de chegar ao ponto de fusão (no fim da conversão, ~22 m), com aceleração de 0,6 × a máx. Pedia ~150 m livres numa rodovia a 18–21 m/s. Na Rio Tapado entravam ~130 veíc./h com a fila cheia. Agora (`may_enter_from`, `merge_arrival`):
  - a chegada ao ponto é com aceleração firme (0,8 × a máx.) até a velocidade da conversão;
  - basta que o seguidor da preferencial não precise frear mais que 2 m/s² no IDM dele (`MERGE_BRAKE`, como o `b_safe` do MOBIL); quem passa antes com folga fica à frente;
  - quem tem a preferência não para mais na linha por quem vem da secundária (antes caía na regra do zíper). Quem já está na conversão convergente e chega antes ao ponto vira o seu **líder projetado** (`merge_ghost`), em vez de só aparecer ao chegar à faixa de saída;
  - zíper: a chegada de quem acabou de sair parado da linha usa aceleração (a 2 m/s constantes parecia longe e os dois entravam juntos);
  - "conversão ocupada" (motivo 5) só com quem está quase parado no começo da curva; andando, é só o líder (IDM). Antes, na rodovia, o de trás parava na linha a 18 m/s.
  - Medido no cenário do app às 7h (48 min): Rio Tapado → rodovia 129 → 330 veíc./h (só a ligação de faixas, sem a brecha nova: 74); 3 sementes: concluídos +760 (~+3 %), freadas bruscas −13 %, colisões 134 → 113. `recife_behavior` (CTTU): concluídos 327 → 339, atraso 42,9 → 42,6 veíc·h, mas a fila de entrada sobe 238 → 288 (não investigado). Teste `merging_street_gets_realistic_gaps` (geometria da Rio Tapado; antes ~140 veículos na fila de entrada, agora < 40). No sintético as freadas bruscas sobem (~250 → ~600 em 30 min), a maioria abaixo de 3 m/s, na linha da rua: a decisão oscila quando a brecha fecha, sem faixa de aceleração.
- `Sim::gate_report` / `entry_stats`: por zona de origem, espera na fila de entrada e tempo na faixa de nascimento.
- **Destino inalcançável dentro da zona** (2026-10-18): um veículo que chega a qualquer nó da zona de destino, sem caminho por dentro dela até o ponto sorteado, sai ali (`stay_cost` → `SINK`). Antes isso só valia para faixas inteiras dentro da zona. Nos portais da divisa, que cobrem as duas pistas, o ponto sorteado podia ser a ponta da outra pista: o veículo empacava no fim da via e virava "perdido". Medido na Visconde de Jequitinhonha (portal de 80 m, 600 veíc./h, 40 min): concluídos 10 → 195, perdidos 39 → 3, fila de 79 veículos no fim da via → 0. `gateway_entry_flow` aceita `GATE_NODES`, `GATE_R` e `GATE_MIN`.

## Cruzamento ocupado, "fechar o cruzamento" e colisões (2026-10-19)
- **Ocupação do ponto de conflito** (`sim/mod.rs`: `occ_by`, `occ_obstacle`): cada conflito entre conversões guarda a meia extensão `w` da área comum (1,2 m / sen do ângulo, até 5,5 m). Ninguém entra numa conversão cujo ponto de conflito está ocupado por quem está dentro do cruzamento (inclusive parado), **com qualquer sinal ou preferência** (`may_enter`, motivo 11 "cruzamento ocupado"). Quem já está na curva, ou chegando à linha já liberado, para antes da área ocupada; dentro da curva também freia se outro veículo da curva concorrente chega antes (última defesa). Na linha, não entra na frente de quem já anda na curva concorrente mesmo sem preferência (ex.: duas esquerdas opostas no mesmo verde). Impasse dentro do cruzamento: após 40 s parado ignora a ocupação (`occDeadlocks`) — na curva **ou num trecho mais curto que o veículo entre dois nós** (antes `may_enter` liberava esse caso, mas `occ_obstacle` seguia retendo quem ainda estava na faixa: "pode entrar? sim, mas retido" para sempre). Quem sai do impasse mantém a decisão depois de arrancar (`occ_go`; senão `wait` zera e ele parava de novo a poucos centímetros) e os outros esperam por ele (`occ_going`), para sair um de cada vez.
- **Fechar o cruzamento** (CTB art. 45): `SimParams.boxBlockPct` (padrão 0; campo "Fecham o cruzamento (%)" no painel de zonas, vai no cenário). Só essa **parcela** dos motoristas (sorteio por `noise(seed do motorista)`, fora do PRNG: com 0 % nada muda) entra com ≥ 1 m livre na saída em vez de comprimento + 2 m, e fica parada na curva se a fila não andar, segurando a transversal. Os demais mantêm o keep-clear.
- **Detector de colisão** (`check_overlaps`, a cada 1 s): carroceria = 4 círculos ao longo da trajetória real (a traseira pode estar na faixa de chegada), pares dentro do mesmo nó em conversões de origem e destino diferentes; um por episódio. `junctionOverlaps` = trajetórias que se cruzam (falha de comportamento), `junctionOverlapsGeom` = curvas que não se cruzam mas passam perto demais. Curvas a < 1,8 m entre eixos viram conflito (`NEAR_CONFLICT`). Um retângulo reto na direção da frente contava colisões falsas em curvas curtas e fechadas.
- Estatísticas: `boxEntries` (entrou sem espaço para sair, com a fila da saída parada) e `boxEntriesBlockers`, `boxStops`, `boxWait` (veíc·s na linha à espera de cruzamento ocupado), colisões. No `report()` (testes): `boxEntries`, `boxWaitVehH`, `junctionOverlaps`. Painel do veículo: "fecha cruzamento", "esperando cruzamento ocupado".
- Teste `box_blocking_applies_only_to_share` (rede de exemplo, 20 min): entradas sem espaço 6 / 49 / 159 com 0 / 30 / 100 %; espera por cruzamento ocupado 24 / 190 / 416 veíc·s; colisões 0.
- Medido no Recife (`mapa-recife-novo.osm`, `recife_behavior`, 4 zonas, 15 min, 3 sementes; `SIM_GEN` multiplica a demanda, `OVERLAP_LOG=1` lista os casos): colisões de comportamento ~8 por execução (antes da ocupação, contadas com o detector antigo: ~75, parte falsa); atraso total 31,8 → 36,5 veíc·h com 0 % (custo de respeitar a ocupação, perto do ruído entre sementes). **Com 30 % o agregado da rede não piorou** (31,0 veíc·h): na demanda testada a fila raramente transborda para o cruzamento; o efeito da Agamenon precisa de cenário de pico calibrado.
- **Decisão antecipada em faixas curtas** (`ahead_stop_at`, chamada em `leader` para o primeiro da fila): no OSM a faixa de chegada a um nó costuma ter 2–10 m (cruzamentos de vários nós, canteiros), e quem cede só avaliava o nó ao entrar nela — já sem distância para parar a 11–13 m/s (era a causa de quase todas as colisões em frente × em frente sem semáforo, vista pelo histórico de cada caso no `OVERLAP_LOG`). Agora, enquanto a próxima faixa é curta (< 30 m), vazia e termina em nó **sem semáforo** dentro da distância de decisão, o veículo avalia já daqui a conversão seguinte (escolhida por `stay_cost` da faixa seguinte) com `may_enter_from` (o mesmo `may_enter`, como se estivesse naquela faixa à distância real), até 3 nós em cadeia. Se lá terá de ceder, para na linha da faixa curta **se ela comporta o veículo inteiro** (comprimento + 1 m); senão para antes do nó atual, sem fechar o nó de trás com a traseira (como no canteiro estreito: espera a brecha das duas pistas). Nessa avaliação de longe a ocupação é estrita (`occ_by` com `strict`): quem segue para uma faixa de saída mais curta que ele não ganha crédito de "vai liberar a tempo" mesmo andando, e conta quem vai entrar na conversão concorrente rumo a ela sem conseguir mais parar. Era a trava dos **retornos curtos de mão dupla** (ex.: Cais do Apolo, trecho de 3,4 m; também Rua Joaquim Rabelo × Av. Norte): quem esperava na ponta B arrancava numa brecha, o do outro lado via ele andando e entrava, o primeiro desistia e parava de novo com a traseira no caminho do segundo — cada um ocupando o ponto de conflito do outro. Na brecha, quem está parado na linha retido por um nó logo adiante (`ahead_held`) também não conta como concorrente. Teste `short_two_way_u_turn_does_not_deadlock` (geometria real do Cais do Apolo; antes travava em 11 de 12 rodadas). Cenário do app às 7h, 48 min, 3 sementes: as travas de retorno somem, concluídos +250 a +380; `recife_behavior` (CTTU): concluídos 316 → 327, atraso 44,0 → 42,9 veíc·h.
- Medido no Recife (18 sementes, 15 min): colisões de comportamento 7,3 → 2,7 por execução (geometria 2,2 → 1,7), atraso total 38,2 → 39,1 veíc·h (dentro do ruído entre sementes, ±5), concluídos 503 → 483 (−4 %). `SIM_SEED0` desloca as 3 sementes do `recife_behavior`; com `OVERLAP_LOG=1` cada caso traz as últimas ~6 s de cada veículo (aresta, s, v, liberado) e quem tem a preferência.
- Testado e descartado: (1) olhar as faixas/curvas **anteriores** da faixa concorrente curta (horizonte por tempo `vfree·(t_me + folga)`, só quem escolheu a curva que leva a ela): colisões ~1,5–3, mas atraso 45 veíc·h e concluídos ~465 — quem atravessa avenida movimentada passa a esperar brechas reais; só com os rápidos (≥ 6 m/s) ainda 40 veíc·h. (2) Chegada de quem já está na curva concorrente estimada com aceleração (não velocidade constante): impasses em uma semente. (3) Preferencial freando ao ver alguém já entrando na curva concorrente: sem ganho.
- Pendência: anel de filas na Av. Dois Rios (cenário do app às 7h, já existia antes): um veículo da parcela que "fecha o cruzamento" parado na curva com a saída cheia, mais filas que voltam ao mesmo nó; não é ocupação mútua de faixa curta.
- Pendências: as colisões que sobram são, em geral, de quem cede a um veículo ainda **antes** da faixa concorrente curta (invisível, item 1 acima); medidas substitutas de segurança (TTC, PET) e a marcação de área de conflito (grade amarela) por nó.

## Furos de vermelho e colisões por causa (2026-10-20)
- Diagnóstico: com `OVERLAP_LOG=1`, o `recife_behavior` agora também lista cada furo de vermelho (`RED`, com as últimas ~6 s do veículo e o estado do sinal no fim de cada faixa: 0 sem semáforo, 1 vermelho, 2 amarelo, 3 verde, 9 dentro da conversão) e cada parada > 2 s dentro do cruzamento (`BOX`). No teste, `illegalPct` = 0, então nenhum furo é intencional.
- **Furos de vermelho (base: 15 em 3 sementes)**:
  - 13 eram um defeito: semáforo no fim de uma faixa curta (5,7–9,2 m) logo depois de um nó sem semáforo ou de uma conversão longa (38 m). O veículo freava na faixa anterior, mas dentro da conversão o `leader` só olhava o veículo da frente. Ele voltava a acelerar e chegava à faixa curta sem distância para parar (três locais: osm 3242030568, 8190979104 e 3244477373).
  - 2 eram dilema do amarelo, ambos a ~50 km/h: um veículo que segue no amarelo com freada confortável e chega à linha 1,6 s depois do vermelho, e um que cruza no amarelo o primeiro nó de um cruzamento de vários nós e encontra o vermelho no segundo.
- **Correção** (`leader`, ramo da conversão): a retenção da faixa de destino curta (< 30 m, não `short_link`) com sinal vermelho, ou amarelo com espaço para parar, também vale para quem já está na conversão.
  - Resultado em 12 sementes pareadas, IC 95 %: furos de vermelho 5,3 → 0,6 (−4,8 ± 1,6); parados dentro do cruzamento 3,3 → 5,8 (+2,6 ± 2,2, dos quais ~0,7 por execução são a fila que antes furava e agora para atrás da faixa curta); atraso, concluídos, colisões e freadas sem diferença.
  - Os furos que restam são todos de dilema do amarelo: o veículo segue no amarelo e o vermelho chega antes da linha.
- Testado e descartado: um keep-clear que considera parada a fila da faixa de saída curta com sinal fechado. Os parados dentro do cruzamento subiram +6,1 ± 2,8, por um efeito em cadeia no nó osm 2043349640.
- **Colisões (3 sementes, 9 episódios)**:
  - 5 de comportamento, todas do mesmo tipo: o veículo com preferência ainda estava na faixa **antes** da faixa concorrente curta (≤ 30 m), muitas vezes a 13–17 m/s. Quem cede não o vê, ou decidiu quando ele estava lá, e entra (osm 2140843632, 1541498330 ×2, 1499415233, 3106350845). É a pendência já registrada acima.
  - 4 de geometria: curvas que não se cruzam mas passam perto, 3 delas com os dois no verde (osm 2043345969 ×2, 9281358133). É defeito de geometria ou de definição de fase, não de comportamento.
- **Correções seguintes** (2026-10-20):
  - **Amarelo pela velocidade da via** (`conn.rs::yellow_for`), conferido no MBST vol. V (CONTRAN 2022, 5.7.1, p. 77): 1 s + v/(2 × 3 m/s²), com mínimo de 3 s até 40 km/h, 4 s em 50–60 km/h e 5 s a partir de 70 km/h, e máximo de 5 s. É calculado por controlador, pela aproximação mais rápida, para os nós dele manterem o mesmo ciclo. Fases editadas à mão ficam como estão.
  - **Decisão no amarelo**: o motorista para se conseguir parar a 3 m/s² (`AMBER_DECEL`, taxa do manual); antes usava a freada confortável (1,8–3,4). Quem decidiu seguir mantém a decisão (`amber_go`) se chegar à linha até 1,5 s de vermelho (`AMBER_COMMIT`), em vez de frear forte e parar depois da linha.
  - **Vermelho mais adiante**: `ahead_stop_at` agora para também diante de um semáforo fechado ao fim de uma faixa curta a até 3 nós à frente. Antes só via o da faixa seguinte. Era a causa de 18 furos por execução no semáforo osm 1737575074, perto da Antônio de Góes.
  - **Quem vem antes da faixa concorrente curta** (`fast_before`): quem cede também vê quem vem a ≥ 9 m/s (`FAST_BEFORE`) na conversão ou na faixa anterior a uma faixa concorrente com menos de 30 m (`SHORT_APPROACH`), com a mesma brecha (`t_me + t_gap`). Usa `lane_in`, as conversões que chegam a cada faixa.
- Resultado (`recife_behavior`, 12 sementes pareadas, semáforos do OSM, contra a versão anterior):
  - furos de vermelho 0,58 → 0,08 por execução;
  - colisões de comportamento 2,8 → 0,6;
  - parados dentro do cruzamento 5,8 → 4,5 (dentro do ruído);
  - **concluídos 446 → 402 (−10 %) e atraso total 40,7 → 45,1 veíc·h (+11 %)**. É o custo de ceder de verdade a quem vem a 30–60 km/h logo antes do cruzamento, espalhado pelas travessias de avenida, sem nenhum gargalo concentrado (`STUCK=20` no `recife_behavior`). A brecha exigida, 5–6 s parado, ainda é menor que a brecha crítica usual para atravessar uma via principal (~6,5 s).
  - Com `CTTU=1`: furos de vermelho 0 em 6 sementes (antes 1–10).
- **CTTU 103 (Antônio de Góes × Manoel de Brito)**: o nó da alça da Manoel de Brito (osm 1639726764, 23 m depois da 1ª pista) saiu do controlador e ficou sem semáforo; a alça (`primary_link`) cede a vez. Com ela em 2 fases, quem virava à esquerda da Manoel de Brito para a Antônio de Góes parava dentro do cruzamento: a faixa de saída tem 5,8 m depois dos recuos e terminava no vermelho da alça. Medido no `cttu_local` (4 sementes, 20 min): parados dentro 6,0 → 1,5, atraso nos nós do controlador 0,85 → 0,50 veíc·h.
- Ferramentas novas (testes ignorados):
  - `cttu_local` (`RECIFE_OSM`, `CTTU_ID`, `CTTU_NOS`, `CTTU_FASES`, `LOCAL_GEN`, `LOCAL_R`, `LOCAL_MIN`, `OVERLAP_LOG`): um controlador com demanda local em 8 zonas ao redor, para testar variantes de nós e fases.
  - No `recife_behavior`: `JUNC=osm1,osm2` mostra o atraso desses nós e dos 5 piores; `STUCK=n` mostra quem está parado há mais de n s no fim.
- Pendências: colisões de geometria (curvas que passam perto com os dois no verde); vermelho geral calculado por (d2 + c)/v (hoje é fixo em 2 s).

## Interface: trilho de ferramentas (2026-10-19)
- **Barra superior** (`ui/Toolbar.tsx`): **Importar ▾** com duas opções explícitas (Mapa `.osm/.pbf` — substitui o mapa; Cenário `.json` — aplica sobre o mapa aberto), **Recife** (abre `public/data/mapa-recife.osm.gz`, recorte de out/2026, descomprimido no navegador com `DecompressionStream`), **Exportar cenário**, zoom e Ajustar. O alternador de modos saiu da barra.
- **Recife** pergunta antes (`ui/RecifeDialog.tsx`, `<dialog>` modal) se entram as **zonas da Pesquisa OD 2018** (com portais na divisa) e os **semáforos da CTTU**; `store.loadRecife({zones, signals})` carrega o mapa e aplica os dois.
- **Trilho à direita** (`ui/Dock.tsx`): Conversões, Faixas, Construção/demolição | Semáforos, Zonas | Camadas (ícones SVG próprios em `ui/Icons.tsx`). Cada ícone abre um painel com um guia de uso no topo; os de ferramenta ligam o modo do mapa (Construção tem Construir/Demolir; Semáforos tem Selecionar/Colocar). Ponto laranja = ferramenta ativa com o painel fechado.
- **Lista de semáforos**: busca por rua ou código CTTU; o semáforo aberto (pela lista ou clicando no mapa) fica destacado e a lista rola até ele; detalhe com ciclo, fases, aproximações, nós, barra do ciclo (verde por fase, amarelo, vermelho geral) e linha do tempo de verde por aproximação.
- Rodapé com os créditos (GitHub e LinkedIn de vitormendonca62).
- **Simulação** fica fora do trilho, num painel fixo à esquerda (`SimDock`), aberto por padrão e recolhível (estado em `localStorage`). **Parâmetros de demanda** (hora, sensibilidade, ônibus, rotas em tempo real, comportamento, semente) ficam nele (`DemandParamsPanel` em `ui/ZonePanel.tsx`); o de Zonas tem só zonas, importação OD e matriz.
- Padrões de demanda = **valores típicos do Recife** (`TYPICAL_PARAMS` em `model/demand.ts`, estimativas comentadas): ônibus 3 %, app 50 %, ignoram a sinalização 5 %, fecham o cruzamento 20 %, viagens na mesma zona ligadas, beta 0,08/min, percepção 0,3; hora 6h30. A matriz da OD importada começa na escala 115 % (`OD_DEFAULT_SCALE` em `model/odImport.ts`). Botão **Usar valores típicos do Recife** aplica sobre parâmetros já salvos (mantém hora e semente). Os padrões do lado Rust (`SimParams::default`) continuam os antigos (só testes).

## Motos como tipo de veículo (versão 2, fase 7) — 2026-11-22
- **Tipo explícito** no núcleo: `KIND_CAR`/`KIND_BUS`/`KIND_MOTO` (`sim/mod.rs`), no snapshot (7ª posição) e no `explain` (`"moto"`). Os testes de tipo usam as constantes. A moto **não** usa faixa exclusiva de ônibus (antes `kind == 0` deixaria) nem entra nas parcelas `busLaneCarPct`/`busStopCarPct`; isso fica para a fase 9.
- **Parâmetros** (estimativas): comprimento 2,0–2,3 m, intervalo 0,6–1,0 s, aceleração 2,8–3,8 m/s², freada confortável 2,5–3,5 m/s², fator de velocidade 1,0–1,2, vão parado da IDM 1,0 m (carro e ônibus seguem com 2,0 m), raio dos discos de colisão 0,5 m. Mesmo número de sorteios do carro. No `short_link` (trecho do canteiro central que conta como parte do cruzamento), a moto usa o comprimento de um carro (4,5 m). Sem isso, num trecho de 3,6 m entre as pistas ela parava no meio do cruzamento e contava como furo de vermelho.
- **Demanda**:
  - `motoShare` (% do fluxo gerado que nasce moto; padrão típico 25 %, estimativa). Usa o mesmo `rng.f()` do sorteio de ônibus (`u < bus` → ônibus, `u < bus + moto` → moto), por isso com 0 % a simulação é **idêntica** (teste `moto_zero_is_identical`; `recife_behavior` idêntico ao do código anterior).
  - `odHourlyMoto` (24 matrizes, veíc./h): células fixas **somadas aos carros**, sem modelo gravitacional, com taxas próprias (`rate_m`, `next_spawn_m`) e PRNG próprio (`rng_moto`), recalculadas junto com a matriz de carros (`refresh_moto`). Com ela, o `motoShare` não vale (campo desabilitado no painel).
  - Vem de `horasMoto` em `od2018_zonas.json` (motocicleta + mototáxi, 1 viagem = 1 moto), gerado pelo `gerar_od.py` a partir dos microdados: ~247 mil motos/dia, 40,4 mil/h às 7h e 30,9 mil/h às 18h na RMR. Os demais CSVs e a matriz de carro saíram idênticos ao regerar. `odImport.ts` passa a matriz pelo mesmo recorte e pelos portais dos carros (`OdImport.hourlyMoto`), com a mesma escala e o mesmo filtro intrazona. As motos não entram na geração nem no perfil das zonas. Importação salva antes disso não tem `hourlyMoto`: o painel pede para reimportar.
- **Métricas**: `Stats.moto_spawned`/`moto_finished` (também contadas em `spawned`/`finished`), `motosActive` no `sim_stats`, 7ª coluna da série por minuto = velocidade média das motos (`SERIES_COLS`, `Charts.tsx`).
- **Interface**: `VehicleLayer` lê o tipo (atributo `float32x3`). A moto é desenhada com 0,9 m de largura e tamanho mínimo na tela menor que o do carro, na mesma cor de velocidade clareada 45 %, e aparece na legenda. Painel da simulação: linha "Motos" e gráfico "Velocidade das motos". Painel de demanda: "Motos no fluxo (%)" e, na caixa da OD, as motos/h da hora.
- **Medidas** (`recife_behavior`, CTTU, 3 sementes; zonas em quadrantes, sem a matriz OD):
  - sem motos: idêntico ao código anterior;
  - com 30 % de motos: 0 colisões novas e 0 impasses; atraso total 42,3 → 34,5 veíc·h; passo 0,67 → 0,6 ms;
  - furo de vermelho: 1 por execução, de **carro** (a base também tem 1–2 com as parcelas de infração ligadas, e 1 na semente 3 com as linhas).
- Com as linhas (`BUS=1`, 6 sementes), ônibus parados > 120 s: base 0/0/0/5/8/0, com 30 % de motos 0/7/0/5/1/0. São filas comuns, sem impasses (Av. Martins de Barros, Recuperação). O critério "= 0" já falhava na base nas sementes 4 e 5.
- **App** (Recife + OD + CTTU + linhas, 7h, 1 min a 5×): ~2,4 mil motos de ~6,4 mil veículos na rede; matriz de motos no mapa ≈ 33,6 mil/h às 7h na escala 1 (medido com a versão aproximada; a exata tem o mesmo total às 7h).
- **Atenção ao build**: o `wasm-opt` 108 do apt (Ubuntu) gera um WASM que falha no navegador (`WebAssembly.Table.grow(): failed to grow table by 4`). Use o binaryen que o `wasm-pack` baixa (versão 130) ou `wasm-pack build core --target web --release --no-opt --out-dir pkg`.
- **Rede do ambiente cloud**: para baixar os microdados, o ambiente precisa liberar `dados.recife.pe.gov.br` e `ckan-storage-download.app.emprel.gov.br` (o portal redireciona o download para esse storage).

## Corredor de motos (versão 2, fase 8) — 2026-11-22
- **Modelo** (`core/src/sim/corridor.rs`): corredor `c` entre as faixas `c` e `c + 1` do mesmo trecho e sentido, sem faixa de ônibus e com ≥ 2,8 m entre os centros (`corr_ok`). A moto no corredor sai de `edge_veh` e fica em `corr_veh[c]` (ordenada por `s`, bits em `corr_bits`); `corr[i]` marca o corredor e `edge[i]` segue sendo uma das duas faixas (a de menor custo até o destino). Desenho no eixo do corredor (`corr_mid`) + `lat`; na conversão, o `lat` da moto fica no sistema da viagem (só motos; carros como antes).
- **Entrada** (`try_corridor`, no lugar da troca de faixa): fluxo ao lado < 20 km/h (`CORR_VMAX`, maior velocidade das duas faixas, pelo primeiro veículo ao lado ou à frente até 40 m), uma das duas faixas serve à rota (+5 s), fora dos primeiros metros da faixa, com folga para as motos do corredor e ninguém invadindo. Entre os dois corredores da faixa, cada moto já na fila conta 1,5 s.
- **No corredor**: líder = moto seguinte, quem invade o corredor (carro no meio de uma troca de faixa, inclusive o resto do deslize; ônibus em faixa estreita) e, para a primeira, a lógica de fim de faixa (`lane_end_lead`, extraída do `leader`). Velocidade até o fluxo + 15 km/h (`CORR_DV`). Para com a frente na linha (o carro para 2 m antes).
- **Saída**: no semáforo, direto na conversão de uma das duas faixas (`corr_pick`): a mais livre, com o carro parado nos 3 s iniciais do verde (`CORR_GREEN_HEAD`) ou atrás com freada ≤ 1,5 m/s² (`CORR_CUT_BRAKE`). No meio da quadra, quando o fluxo passa de 40 km/h (`CORR_VOUT`), com vão de troca comum. Obrigatória (rota, ou 46 m antes de nó sem semáforo): basta caber, com freada ≤ 4 m/s² atrás; sem vão, liga a seta e entra em `wants` (cortesia).
- **Os outros veículos**: não trocam de faixa por cima de moto no corredor (`corr_blocks`, `lc_why = 6`, conta o avanço relativo em 2 s de deslize); seguem a moto que ainda está saindo de lado da faixa deles (`corr_lane_intruder`, também na conversão que chega à faixa); nascimento não ocorre ao lado de moto deslizando.
- **Métricas**: `Stats.corridor_entries`, `corridor_s` (moto·s), `moto_travel_sum`; `motosInCorridor`/`corridorEntries` no `sim_stats` (painel: "· N no corredor").
- **Medidas** — avenida de teste (3 faixas, semáforo, 30 % de motos, 12 sementes, `corridor_measure`), viagem média moto / carro, sem → com corredor: 1800/h 55,8 → 55,4 s / 59,9 → 61,7 s; 2100/h 61,9 → 62,5 / 65,6 → 70,6; 2400/h 91,1 → 83,4 / 93,5 → 108,7; 2700/h 137,6 → 106,9 / 139,8 → 145,2. Freadas bruscas ~2,4× (a maioria das próprias motos no corredor). A linha de retenção é de fila única por faixa: o que as motos ganham na saturação sai em parte do tempo dos carros.
- **Recife** (`recife_behavior`, CTTU, 30 % de motos, 3 sementes), sem → com corredor: atraso 34,5 → 31,4 veíc·h, 0 sobreposições moto × faixa, 0 colisões novas no cruzamento, passo ~0,6 ms nos dois. Com as linhas (`BUS=1`): atraso 33,5 → 34,6 veíc·h (dentro da variação entre sementes), ônibus parados > 120 s 0/7/0 → 0/0/13, passo 0,71–0,76 → 0,70–0,78 ms.
- **App** (Recife + OD + CTTU + linhas, 7h): ~190 motos no corredor aos 10 min, de ~4,4 mil motos na rede.
- **Build**: com o `target` compartilhado entre duas cópias do repositório, o cargo pode reaproveitar o WASM da outra cópia; na dúvida, `touch core/src/lib.rs` antes do `wasm-pack`.

## Motos por parcela (versão 2, fase 9) — 2026-11-23
- **Parcelas** (`SimParams`): `moto_red_pct`, `moto_bus_lane_pct`, `moto_contra_pct`, `moto_corr_fast_pct`, padrão 0 no
  núcleo. Sorteio no nascimento, só de motos, por `noise(seed do motorista, chave)` fora do PRNG (`Sim::moto_parcels`),
  guardado em `moto_beh` (bits `MB_RED`, `MB_BUS`, `MB_CONTRA`, `MB_FAST`; `MB_REDGO` é estado). Com tudo em 0 (ou sem
  motos) a simulação é idêntica (`moto_parcels_zero_is_identical`). No app, os valores típicos do Recife são 10/15/5/20 %
  (estimativas, sem medição local), no bloco "Motociclistas (%)" do painel de demanda.
- **Avançar o vermelho** (`may_enter_from`): parada na linha (< 5 m, v < 0,5) há ≥ 2 s (`MOTO_RED_WAIT`), fora de
  `short_link`, a moto avalia o nó como se não tivesse preferência sobre ninguém (ocupação, curva concorrente e quem
  chega com o verde), com brecha de 4 s (`MOTO_RED_GAP`), sem paciência. Depois de arrancar mantém a decisão
  (`MB_REDGO`, limpo ao entrar na conversão). Não conta em `red_runs` (que continua medindo defeito): vai em
  `Stats.moto_red_go` (`motoRedGo`). Vale também para a moto do corredor (passa pelo `may_enter`). Na avenida de teste
  com o corredor, 89 avanços em 15 min, 0 colisões, 0 furos.
- **Faixa de ônibus**: a parcela recebe `bus_ok`; `bus_lane_ok` passou a valer para todo não ônibus da parcela (antes só
  carros). A moto não para no ponto (`stop_car` segue só de carros) e não há corredor ao lado da faixa de ônibus.
- **Corredor rápido**: limites por moto (`corr_vmax/vout/dv` em `corridor.rs`): a parcela entra abaixo de 40 km/h,
  sai acima de 60 km/h e anda até +25 km/h sobre o fluxo (os demais, 20/40 km/h e +15). Na avenida de 3 faixas a
  3000 veíc./h, entradas no corredor 246 → 299 com 100 %.
- **Contramão em trecho curto de mão única** (`sim/contra.rs`; decisão do usuário: atalho na mão única, não
  ultrapassagem pela faixa oposta). Só com `moto_contra_pct > 0`:
  - para cada trecho `oneway` de 15–80 m, de terciária a `living_street`, sem rotatória, `link`, faixa de ônibus nem
    `layer`, a simulação cria uma faixa `contra` (sentido 1, na borda esquerda do trecho a 0,5 m, `rank` 100, `vfree`
    ≤ 25 km/h), **depois** das faixas da rede: `nl` da simulação passa a ser maior que o da rede e `LaneRouter::new`
    recebe a chave (trecho, sentido) de cada faixa em vez da rede. No Recife são 1.045 faixas;
  - entradas (no nó final do trecho, uma faixa por aproximação, pela manobra; `conn::turn_curve`) são `moto_only`:
    ficam fora do roteador e só a parcela as escolhe em `stay_cost`, com +8 s (`CONTRA_PEN`). Saídas (no nó inicial)
    entram no roteador, então o custo da contramão até o destino é conhecido. Conversões de entrada e saída têm
    `rank` 100 (cedem a todos);
  - quem vem de frente: a faixa real do lado da borda (idx 0) e a contramão se excluem. A moto só entra com ela vazia
    e ninguém entrando (`contra_clear`, motivo 12); quem vai entrar nela (conversão, troca de faixa, saída do corredor,
    nascimento) espera (`contra_busy`, motivo 13). Parada > 40 s na saída, a moto segue;
  - métricas: a contramão fica fora do mapa de calor; `contra_entries`/`contra_s`, `motosContra`/`contraEntries`;
    `contra_conflicts` (testes) confere que ninguém fica de frente com a moto.
  - Teste `moto_contra_short_oneway_shortcut` (atalho de 60 m contra uma volta de ~260 m): 62 entradas em 20 min,
    viagem média das motos 39,0 → 37,3 s, nenhum conflito de frente.
- **Recife** (`recife_behavior`, CTTU, 30 % de motos, zonas em quadrantes; base → parcelas típicas, 6 sementes):
  - concluídos 404 → 419, atraso 30,2 → 32,3 veíc·h (dentro da variação entre sementes), passo 0,70 → 0,73 ms;
  - avanços do vermelho ~40–77 por execução, contramão 0–1 entradas (as zonas em quadrantes quase não pedem atalhos),
    sobreposições moto × faixa (corredor e contramão) 0;
  - colisões no cruzamento 0–1 por execução, nos dois casos nos nós de geometria já conhecidos (osm 2043345969,
    8190979101, 9281358133);
  - motos paradas > 120 s (amostras a cada 5 s): base 0/39/0/14/0/123, típicas 302/56/2/380/0/6. Pelo `MOTO_STUCK=1`
    (novo no `recife_behavior`), são motos em filas comuns (Av. Prof. Moraes Rego, Rua Massaranduba), a maioria sem
    parcela; nenhuma na contramão ou retida por ela;
  - com as linhas (`BUS=1`, 3 sementes): ônibus parados > 120 s 0/0/13 → 0/31/0, passo 0,93 → 0,91 ms.
  - Com as quatro parcelas em 100 %: ~660 avanços do vermelho e 5–8 entradas na contramão por execução, sem
    sobreposição moto × faixa.
- **Correção (2026-11-24): moto presa no fim do corredor** (visto no app, Rua Paissandú, nó sem semáforo: duas motos
  paradas por 400+ s). Causas:
  - `Sim::idm`, usada nas checagens de troca de faixa e de saída do corredor, usava o vão parado de carro (2 m) também
    para motos; o passo usa 1 m. A moto de trás, parada a 1 m da que pedia para sair do corredor e cedendo a ela por
    cortesia, parecia precisar de ~9 m/s² de freada, e a saída era recusada para sempre. Agora `s0_of` (1 m moto, 2 m
    os demais) vale no passo e no `idm`;
  - saída obrigatória do corredor com quem vem atrás parado: basta caber (`MIN_GAP`), sem a checagem de freada;
  - entre carros parados a 2 m uma moto não cabe: com a saída pedida (seta), a moto avança no corredor até a linha (em
    vez de parar 6 m antes) e quem vem atrás cede a ela com qualquer vão positivo (`courtesy`, antes > 1 m);
  - cartão do veículo: a moto no corredor mostra "corredor" e a moto seguinte do corredor como líder (antes, o 2º
    veículo da faixa, com vão negativo).
  - Teste `corridor_forced_exit_never_deadlocks` (3 faixas afunilando para 1 em nó sem semáforo, 1800 veíc./h, 40 % de
    motos, 3 sementes): antes 967 s de espera no corredor e 81 concluídos em 20 min; agora no máximo 13–67 s e 449–466
    concluídos.
  - Recife (`recife_behavior`, CTTU, `MOTO_STUCK=1`, 6 sementes): nenhuma moto presa no corredor; amostras de motos
    paradas > 120 s, base 0/1/50/12/134/31 e com as parcelas típicas 1/212/47/43/0/10, todas de filas inteiras paradas
    em faixas comuns (ex.: faixa 15811, a fila toda espera > 120 s), como antes da correção.

