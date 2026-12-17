# 03 — Mecanismos

> Estudo que orientou o projeto. Estão na versão 1.0: o motor NTFS (§1), a Lixeira (§2.3), a
> listagem de cópias de sombra (§2.4), a conferência de TRIM (§3) e a busca por conteúdo (§5, sem
> a remontagem geral de fragmentados). Não estão: `$UsnJrnl`, `$LogFile`, `thumbcache`,
> reparo de arquivos (§6) e a pontuação de 0 a 100 (§7), trocada pelas condições descritas em
> [02](02-arquitetura.md).

Como cada parte funciona por dentro: os registros do `$MFT`, os índices B+ `$I30` das pastas e tudo
o que existe ao redor deles. As "fases" citadas no texto são ideias para depois da 1.0, sem data.

## 1. Motor NTFS (`lazaro-ntfs`)

### 1.1 Boot sector

| Offset | Tam. | Campo | Uso |
|---|---|---|---|
| `0x03` | 8 | OEM ID `"NTFS    "` | identificação |
| `0x0B` | 2 | bytes por setor | geometria |
| `0x0D` | 1 | setores por cluster (valor > `0x80` significa 2^(256−v), para clusters > 64 KiB) | geometria |
| `0x28` | 8 | total de setores | tamanho do volume |
| `0x30` | 8 | LCN do `$MFT` | ponto de partida |
| `0x38` | 8 | LCN do `$MFTMirr` | redundância |
| `0x40` | 1 (i8) | tamanho do registro MFT: v > 0 → v clusters; v < 0 → 2^(−v) bytes (`0xF6` → 1024) | parse |
| `0x44` | 1 (i8) | tamanho do buffer de índice (mesma regra) | parse |
| `0x48` | 8 | número de série do volume | identidade da fonte |
| `0x1FE` | 2 | `0x55AA` | validação |

Há uma cópia de backup no último setor do volume, lida com `FSCTL_ALLOW_EXTENDED_DASD_IO`. Se
o boot sector primário estiver danificado, usa-se o backup. Se os dois estiverem, a geometria
é inferida do próprio `$MFT`, achado por varredura de registros `FILE` (§1.7).

### 1.2 Registro MFT

Cabeçalho:

| Offset | Campo | Offset | Campo |
|---|---|---|---|
| `0x00` | `"FILE"` (ou `"BAAD"`) | `0x16` | flags: `0x01` em uso, `0x02` diretório |
| `0x04` | offset do *update sequence array* (USA) | `0x18` | bytes usados |
| `0x06` | tamanho da USA em u16 (inclui o USN) | `0x1C` | bytes alocados |
| `0x08` | LSN do `$LogFile` da última alteração | `0x20` | referência ao registro-base (≠ 0 → registro de extensão) |
| `0x10` | número de sequência | `0x28` | próximo id de atributo |
| `0x12` | contagem de hard links | `0x2C` | número do próprio registro (XP+) |
| `0x14` | offset do primeiro atributo | | |

**Fixups** (obrigatório antes de qualquer parse; o NTFS protege contra escrita "rasgada"
substituindo os 2 últimos bytes de cada bloco de 512 B):

```
usa_off = u16 @0x04 ; usa_len = u16 @0x06 ; usn = u16 @usa_off
para i em 1..usa_len:
    pos = i*512 - 2
    se pos + 2 > tamanho_registro: pare
    se u16 @pos != usn: marque o bloco i como "rasgado" e CONTINUE   // não descarta o registro
    u16 @pos = u16 @(usa_off + 2*i)
```

Um registro com bloco rasgado continua sendo processado. Os atributos que caem no bloco
afetado ficam com confiança reduzida.

**Atributos:** cabeçalho comum com tipo (u32), tamanho (u32), flag não residente, nome, flags
(`0x0001` comprimido, `0x4000` cifrado/EFS, `0x8000` esparso) e id. No residente, o valor está
no próprio registro. No não residente: VCN inicial/final, offset da runlist, unidade de
compressão, tamanho alocado, real e inicializado.

| Tipo | Atributo | Para que serve aqui |
|---|---|---|
| `0x10` | `$STANDARD_INFORMATION` | 4 timestamps (C/M/MFT-alterado/A), atributos DOS |
| `0x20` | `$ATTRIBUTE_LIST` | atributos espalhados em registros de extensão |
| `0x30` | `$FILE_NAME` | nome, **pai**, 4 timestamps próprios, tamanhos, namespace |
| `0x80` | `$DATA` | conteúdo (sem nome) e ADS (com nome, ex.: `Zone.Identifier`) |
| `0x90`/`0xA0`/`0xB0` | `$INDEX_ROOT` / `$INDEX_ALLOCATION` / `$BITMAP` | índices de diretório |
| `0xC0` | `$REPARSE_POINT` | links, OneDrive (placeholders), WOF |
| `0x100` | `$LOGGED_UTILITY_STREAM` | metadados de EFS |
| `0xFFFFFFFF` | fim | — |

**Runlist** (onde estão os clusters):

```
lcn = 0 ; vcn = vcn_inicial ; n = 0
loop:
    h = próximo_byte() ; se h == 0: fim
    tl = h & 0x0F ; to = h >> 4
    se tl == 0 ou tl > 8 ou to > 8: runlist corrompida → trunca aqui, marca extent "incerto"
    len = uint_le(tl)
    se to == 0:  emite Esparso(vcn, len)                // sem clusters: lê como zero
    senão:       lcn += int_le_com_sinal(to)            // relativo ao run anterior
                 se lcn < 0 ou lcn + len > total_clusters: marca "suspeito"
                 emite Run(vcn, lcn, len)
    vcn += len ; n += 1
    se vcn > vcn_final + 1 ou n > LIMITE: corrompida → trunca
```

**Particularidades suportadas:**
- **`$ATTRIBUTE_LIST`:** arquivos muito fragmentados espalham `$DATA` por registros de extensão.
  Num arquivo apagado, as extensões também estão livres. Um índice reverso pelo campo
  "registro-base" (`0x20`) acha todas, com checagem de sequência.
- **Compressão NTFS (LZNT1):** unidade de compressão de 16 clusters. Uma unidade com menos de 16
  clusters reais seguidos de esparsos está comprimida; com 16 reais, está crua; toda esparsa,
  são zeros.
- **Tamanho inicializado < tamanho real:** os bytes além do inicializado são zero por definição
  e não são lidos do disco (ler seria pegar lixo).
- **EFS:** recuperamos os bytes cifrados e marcamos como tal. Decifrar exige a chave do usuário
  e fica fora de escopo.
- **Placeholders do OneDrive:** marcados como "conteúdo na nuvem"; a recuperação é pela lixeira
  do OneDrive, não pelo disco.
- **Slack do registro** (entre bytes usados e alocados): pode conter atributos antigos. Faz-se
  parse heurístico, com confiança reduzida.

### 1.3 Leitura do `$MFT`

1. O registro 0 dá a runlist do `$DATA`, ou seja, os extents do `$MFT`.
2. Leitura sequencial em blocos grandes; parse paralelo por fatias (cada registro é
   independente).
3. O `$MFT:$BITMAP` diz quais registros estão em uso. Divergência com a flag `0x01` é
   registrada: indica volume ao vivo com metadados ainda em cache, ou inconsistência.
4. Registro 0 danificado → `$MFTMirr` (cópia dos 4 primeiros registros) → se tudo falhar,
   modo órfão (§1.7).

### 1.4 Classificação de registros

| Estado | Critério |
|---|---|
| Vivo | assinatura OK, flag `0x01` |
| Apagado | assinatura OK, flag `0x01` = 0, possui `$FILE_NAME` |
| Extensão | registro-base ≠ 0 |
| Danificado | `"BAAD"` ou fixup divergente: extrai o que der, com confiança reduzida |
| Vazio | zeros ou sem atributos |

### 1.5 Reconstrução de caminhos

```
caminho(r):
    se r == 5: devolve "\"                                   // raiz
    se r em visitando: devolve $Órfãos\<r>                   // ciclo
    fn  = melhor $FILE_NAME de r   (Win32 > Win32&DOS > POSIX > DOS)
    ref = fn.pai                   (registro + sequência)
    p   = mft[ref.registro]
    se p.seq == ref.seq                         → pai correto (vivo, ou apagado sem incremento)
    senão se !p.em_uso e p.seq == ref.seq + 1   → pai correto, apagado depois (seq incrementada)
    senão                                       → pai reutilizado: $Órfãos\<ref.registro>\
    devolve caminho(p) + "\" + fn.nome          (memoizado)
```

Hard links (vários `$FILE_NAME` com pais diferentes) geram todos os caminhos. Um diretório
apagado que ainda tem `$INDEX_ROOT`/`$INDEX_ALLOCATION` legíveis também lista seus filhos
(§1.6), o que costura de volta árvores inteiras.

### 1.6 Índices `$I30` e seu slack

Um buffer `INDX` (normalmente 4 KiB) tem assinatura, fixups, LSN, VCN e o cabeçalho do nó em
`0x18` (offset da 1ª entrada, bytes em uso, bytes alocados, flags). Cada entrada traz:
`FileRef` do arquivo, tamanho da entrada, tamanho da chave, flags (`0x01` tem sub-nó, `0x02`
última) e a chave, que é uma **cópia da estrutura `$FILE_NAME`**.

Quando uma entrada é removida, as seguintes são deslocadas e os bytes antigos ficam **entre
"bytes em uso" e "bytes alocados"**. Essa região é varrida em busca de estruturas `$FILE_NAME`
plausíveis, validadas por:

- **pai == o próprio diretório dono do buffer** (o critério mais forte);
- os 4 timestamps numa faixa plausível (1990 até agora + 1 dia);
- tamanho do nome entre 1 e 255, namespace entre 0 e 3, UTF-16 válido e sem caracteres
  proibidos;
- tamanho alocado ≥ tamanho real.

Cada entrada recuperada dá nome, `FileRef`, tamanhos e 4 datas. Se o registro MFT apontado já
foi reutilizado (sequência diferente), ainda sabemos que **existiu** um arquivo com aquele nome,
tamanho e datas. Esse "só metadados" vira chave de fusão com o carving: um arquivo carved com
exatamente aquele tamanho e tipo recebe o nome (§4). O mesmo vale para o slack do
`$INDEX_ROOT` residente, em diretórios pequenos.

### 1.7 Registros órfãos no espaço não alocado

No estágio S4, cada cluster não alocado é testado para `"FILE"` a cada tamanho de registro
(1 KiB) e para `"INDX"` no início do cluster. Fontes típicas: o `$MFT` de uma formatação
anterior (formatação rápida cria um MFT novo e pequeno; o antigo fica no espaço livre), cópias
antigas e MFTs de partições apagadas. Isso recupera **a árvore inteira de um volume
reformatado**, com nomes e runlists, algo que só carving não consegue.

### 1.8 Leitura de arquivos travados

O motor é um leitor NTFS completo, então qualquer arquivo pode ser lido pela runlist, sem
passar pelo sistema de arquivos e sem o bloqueio que o Windows impõe: `pagefile.sys`,
`hiberfil.sys`, `thumbcache_*.db` em uso, `Windows.edb`, `NTUSER.DAT`. Num volume ao vivo, o
conteúdo pode estar no meio de uma atualização, o que é aceitável para artefatos.

## 2. Fontes complementares

### 2.1 `$UsnJrnl:$J`

- Localização: registro chamado `$UsnJrnl` com pai `$Extend` (registro 11), fluxo `$J`. O
  tamanho lógico é enorme e o começo é esparso; só a cauda tem dados.
- Registros `USN_RECORD_V2` (alinhados em 8 bytes): tamanho, versão, `FileReferenceNumber`,
  `ParentFileReferenceNumber`, USN, timestamp, `Reason`, atributos, nome. `V3` (IDs de 128 bits)
  também é suportado.
- Motivos relevantes: `FILE_CREATE` `0x100`, `FILE_DELETE` `0x200`, `RENAME_OLD_NAME` `0x1000`,
  `RENAME_NEW_NAME` `0x2000`, `DATA_OVERWRITE` `0x1`, `DATA_EXTEND` `0x2`,
  `DATA_TRUNCATION` `0x4`, `CLOSE` `0x80000000`.
- Usos: (1) **linha do tempo**, ou seja, quando cada arquivo foi apagado; (2) nomes de arquivos
  cujo registro MFT já foi reutilizado; (3) a cadeia "renomeado para `$R…`" → "apagado",
  que liga um arquivo à passagem pela Lixeira.
- Num volume ao vivo, `FSCTL_READ_USN_JOURNAL` serve como verificação cruzada do parse bruto.

### 2.2 `$LogFile` (fase 4)

Duas páginas de restart (`RSTR`) mais páginas de log (`RCRD`), ambas com fixups. Os registros
LFS carregam operações redo/undo. As que interessam: `InitializeFileRecordSegment`,
`DeallocateFileRecordSegment`, `AddIndexEntryAllocation`/`DeleteIndexEntryAllocation`,
`UpdateResidentValue`, `SetNewAttributeSizes` e, principalmente, **`UpdateMappingPairs`**,
que pode conter a runlist de um arquivo recém-apagado cujo registro MFT já foi reutilizado. É
circular e num C: movimentado cobre de minutos a horas. A complexidade é alta, por isso fica
para a fase 4.

### 2.3 Lixeira

- `$I` v1 (Vista a 8.1): versão = 1 (u64), tamanho original (u64), FILETIME da exclusão (u64),
  caminho fixo de 260 caracteres UTF-16.
- `$I` v2 (Windows 10+): versão = 2, tamanho, FILETIME, comprimento do caminho em caracteres
  (u32), caminho UTF-16.
- Casos:
  - **Lixeira não esvaziada:** o `$R` está vivo; recuperação trivial, com o caminho original
    vindo do `$I`.
  - **Esvaziada:** o `$I` está apagado mas **residente**, então o registro MFT dá o caminho
    original e a data. O `$R` apagado tem runlist, que leva aos dados (se não houver TRIM nem
    sobrescrita). O par `$I`↔`$R` se forma pelo sufixo comum.
  - **`$R` de diretório:** é uma subárvore inteira, reconstruída normalmente.

### 2.4 Shadow Copies (Versões Anteriores)

- **Enumeração sem COM:** sondar `\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopyN` para
  N = 1..K. Cada snapshot é associado ao volume original pelo número de série NTFS do boot
  sector (o snapshot preserva o do original). A data de criação vem do catálogo VSS em
  `System Volume Information` (formato documentado pelo projeto libvshadow) ou, opcionalmente,
  do WMI `Win32_ShadowCopy`.
- Cada snapshot é um `BlockSource` e passa pelo motor NTFS completo. A **diferença** contra o
  volume atual (arquivos presentes no snapshot e ausentes agora) dá os candidatos de melhor
  qualidade possível: cópias íntegras do momento do snapshot. Os registros apagados *dentro* do
  snapshot também entram.
- Ler snapshot não escreve nada. O Lázaro nunca cria um: isso gravaria na unidade.
- Os snapshots só aparecem como dispositivos com o sistema ao vivo. Numa imagem, seria preciso
  interpretar o armazenamento VSS diretamente (formato libvshadow), o que fica para fase
  posterior.

### 2.5 `thumbcache`

- Local: `%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_{16,32,48,96,256,768,1280,1920,2560,sr,wide,exif,wide_alternate,custom_stream}.db`
  e `thumbcache_idx.db`.
- Formato: cabeçalho de arquivo `"CMMM"` e entradas `"CMMM"`, cada uma com o hash de 64 bits
  (`ThumbnailCacheId`), tamanhos, checksums e o payload (JPEG, PNG ou BMP). Os campos variam
  entre versões do Windows, por isso há um parser por versão, com fixtures de teste.
- Lido pelo leitor NTFS mesmo com o arquivo em uso. Se a Limpeza de Disco apagou os `.db`, os
  próprios `.db` apagados são recuperados como qualquer arquivo.
- **Carving dentro do `.db`:** slots livres no arquivo podem conter miniaturas antigas.
- **Miniatura → caminho original:** `ThumbnailCacheId` ↔ índice do Windows Search
  (`Windows.edb`, banco ESE, propriedade `System.ThumbnailCacheId`) ↔ caminho. Parse de ESE fica
  para a fase 5. Antes disso, as miniaturas são agrupadas e exibidas para reconhecimento visual.

### 2.6 Outros artefatos (fases 4 e 5)

- **LNK e Jump Lists** (Jump Lists automáticas são arquivos OLE2 com fluxos LNK): provam que um
  arquivo existiu no caminho X, com tamanho, datas e a referência MFT do alvo nos blocos de
  extensão.
- **`pagefile.sys`:** carving direto (não é comprimido).
- **`hiberfil.sys`:** comprimido desde o Windows 8 (Xpress); descomprimir e depois fazer carving.

## 3. Mapa de clusters e recuperabilidade

### 3.1 Mapas (bitmaps Roaring)

| Mapa | Origem |
|---|---|
| `allocated` | `$Bitmap` (ao vivo, também `FSCTL_GET_VOLUME_BITMAP` para comparar) |
| `owned` | runlists de todos os registros vivos, mais um índice de intervalos ordenado `(lcn, len, dono)` para saber **quem** é o dono |
| `deleted_claims` | runlists de registros apagados (podem se sobrepor) |
| `zero` | clusters que leem só zeros (amostra em S3, completo em S4) |
| `unreadable` | erros de leitura |
| `class-*` | classificação de conteúdo (S4, §5.2) |
| `claimed` | clusters já atribuídos a um arquivo validado (L2+) |

Cluster alocado no `$Bitmap` sem dono vivo é registrado (metadado do sistema ou inconsistência).

### 3.2 Estado de cada extent de um arquivo apagado

```
para cada run (lcn, len) do arquivo apagado:
    se esparso                          → Esparso (zeros legítimos)
    para cada sub-faixa:
        se ∈ owned                      → Sobrescrito(dono)        // o conteúdo atual é do dono
        senão se ∈ allocated            → Suspeito
        senão (livre):
            ler (amostra em S3; integral na extração)
            se ilegível                 → Ilegível
            se tudo zero:
                se mídia com TRIM e o tipo esperado não é compatível com zeros
                                        → Zerado (TRIM provável)
                senão                   → Zero (ambíguo)
            se outro apagado reivindica → Conflito (§3.3)
            senão                       → Livre-com-dados (candidato; confirmado na validação)
```

### 3.3 Conflito entre apagados

Dois registros apagados que reivindicam o mesmo cluster: quem foi alocado por último gravou por
último. Os sinais de recência são o LSN no cabeçalho do registro (`0x08`), os timestamps
`$SI`/`$FN` e o USN da exclusão. Em seguida vem a checagem de conteúdo: o candidato cujo tipo
valida contra o cluster vence, e o outro fica Parcial. Conflitos aparecem no relatório; nunca
são resolvidos em silêncio.

### 3.4 Detecção de TRIM

- **No dispositivo:** `StorageDeviceTrimProperty` mais `DisableDeleteNotify`.
- **Empírica:** amostra aleatória de ~10 mil clusters livres segundo o `$Bitmap` e a fração
  que é toda zero, com intervalo de confiança. SSD com RZAT tende a ~100%; HDD, bem menos.
- **Por arquivo:** extents apagados todos zero quando o tipo esperado é de alta entropia (um
  JPEG) → `Zerado (TRIM)`.

## 4. Fusão de evidências

| Chave | Liga |
|---|---|
| `FileRef` (registro + sequência) | MFT apagado ↔ slack de INDX ↔ USN ↔ `$LogFile` ↔ LNK |
| LCN inicial | 1º run do MFT apagado ↔ offset de cabeçalho achado por carving |
| (nome, tamanho, datas) | INDX/USN/`$I` ↔ MFT de um snapshot VSS |
| tamanho exato + tipo | metadados órfãos (INDX/USN) ↔ arquivo carved (que assim ganha nome) |
| hash de conteúdo | VSS ↔ extração do volume ↔ carving (deduplicação) |
| `ThumbnailCacheId` | thumbcache ↔ `Windows.edb` ↔ caminho (fase 5) |

O resultado é **uma entrada com várias evidências**. O conteúdo é escolhido da melhor fonte
(VSS íntegro > runlist MFT validada > carving validado > parcial), e as alternativas continuam
disponíveis.

## 5. Carving (`lazaro-carve`)

### 5.1 Onde

- **Padrão:** clusters não alocados, menos os zerados.
- **Forense:** volume inteiro, *file slack* (cauda do último cluster de arquivos vivos), slack
  de registros MFT, e dentro de `pagefile`, `hiberfil` e dos `.db` de thumbcache.

### 5.2 Classificação de clusters

Características por cluster de 4 KiB: preenchimento constante; entropia de Shannon; proporção
de ASCII imprimível e de UTF-16LE; estruturas conhecidas (`FILE`, `INDX`, `PK`...); e o
**discriminador de JPEG**:

> Nos dados de entropia de um JPEG, todo `0xFF` é seguido de `0x00`, `0xD0`–`0xD7` (RST) ou
> `0xD9` (EOI): 10 valores em 256. Um bloco aleatório de alta entropia (ZIP, cifrado) tem uns
> 16 bytes `0xFF` em 4 KiB. A chance de ele passar nessa regra por acaso é cerca de
> (10/256)^16 ≈ 10⁻²². Um cluster de 4 KiB basta para dizer "isto é miolo de JPEG", sem
> cabeçalho.

As classes alimentam: (a) o pool de busca de fragmentos; (b) o mapa do disco; (c) estatísticas.

### 5.3 Cabeçalhos

Aho-Corasick sobre as assinaturas, com três modos de alinhamento: **cluster** (padrão; no NTFS
os arquivos começam em fronteira de cluster, então o custo é desprezível e os falsos positivos
caem muito), **setor** (512 B, para FAT e outros) e **byte** (forense, para arquivos embutidos).

### 5.4 Validadores estruturais

| Formato | Assinatura | Como determina o tamanho | Validação forte |
|---|---|---|---|
| JPEG | `FF D8 FF` | percorre os segmentos; ECS até `EOI` (progressivo: várias `SOS`) | decodificação Huffman completa com decoder próprio, que informa o **primeiro MCU inválido** |
| PNG | `89 50 4E 47 0D 0A 1A 0A` | cadeia de chunks até `IEND` | CRC32 de cada chunk + inflate do `IDAT` |
| GIF | `GIF87a` / `GIF89a` | blocos até `0x3B` | decodificação LZW |
| BMP | `BM` | campo de tamanho | coerência do cabeçalho com as dimensões |
| TIFF / RAW (CR2, NEF, ARW, DNG) | `II*\0` / `MM\0*` | max(offset + tamanho) de IFDs, strips e tiles | coerência dos IFDs; preview JPEG embutido |
| HEIC/HEIF, MP4, MOV, 3GP | `ftyp` no offset 4 | soma das boxes de topo (`size == 1` → 64 bits; `0` → até o fim) | árvore de boxes coerente; `iloc`/`stco` apontando para dentro do arquivo |
| WEBP / AVI / WAV | `RIFF....WEBP` etc. | campo RIFF | chunks |
| PDF | `%PDF-` | último `%%EOF` coerente com `startxref` | xref e objetos |
| ZIP / DOCX / XLSX / PPTX | `PK\x03\x04` | EOCD (ou ZIP64) | CRC32 de cada membro após inflate; tipo OOXML por `[Content_Types].xml` |
| OLE2 (DOC/XLS/PPT/MSG) | `D0 CF 11 E0 A1 B1 1A E1` | FAT do CFB | cadeias de setores coerentes |
| SQLite | `SQLite format 3\0` | page_size × page_count | páginas de b-tree |
| MP3 | `ID3` / frame sync | cadeia de frames | consistência de cabeçalhos |

Novos formatos entram implementando um trait:

```rust
pub trait Carver: Send + Sync {
    fn signatures(&self) -> &[Signature];
    /// Percorre a estrutura a partir do cabeçalho. Nunca lê além do orçamento.
    fn walk(&self, r: &mut dyn CarveReader, budget: &Budget) -> CarveOutcome;
}
pub struct CarveOutcome {
    pub len: Option<u64>,              // tamanho determinado (L1+)
    pub level: ValidationLevel,        // L0..L3
    pub first_error: Option<u64>,      // candidato a ponto de fragmentação
    pub meta: CarvedMeta,              // dimensões, EXIF Make/Model, datas internas...
}
```

### 5.5 Níveis de validação

| Nível | Significado |
|---|---|
| L0 | assinatura confere |
| L1 | estrutura percorrida sem contradição; tamanho determinado |
| L2 | checksums internos conferem (CRC de PNG/ZIP) ou o fluxo comprimido decodifica sem erro |
| L3 | conteúdo decodificado por completo (a imagem renderiza inteira) |

### 5.6 Fragmentação

O alocador do NTFS tenta gravar contíguo, mas num volume 80% cheio (o C:) a fragmentação é
bem mais provável. Quando há runlist (MFT), fragmentação não é problema. Ela só importa no
carving, quando os metadados se perderam.

1. **Ponto de fragmentação:** o primeiro ponto onde a validação falha (CRC do chunk *k*, erro de
   Huffman no MCU *m*, erro de inflate), recuado até a fronteira de cluster anterior. Para JPEG,
   o erro de Huffman pode aparecer alguns bytes depois da fronteira real. Por isso também se
   usa teste de hipótese sequencial sobre as características dos clusters (Pal, Sencar e Memon,
   DFRWS 2008) e a descontinuidade na imagem (salto de DC, borda entre linhas de MCU).
2. **Pool de candidatos:** clusters não alocados, ainda não reivindicados e da classe certa (por
   exemplo, "miolo de JPEG", §5.2).
3. **Bifragment gap carving** (Garfinkel, DFRWS 2007): para arquivos de dois fragmentos, testa
   lacunas crescentes até a validação passar, dentro de uma janela limitada.
4. **Multi-fragmento (JPEG):** remontagem gulosa por caminhos (Pal e Memon, IEEE TIP 2006). O
   decoder salva o estado (posição de bits, preditores DC, posição na grade de MCUs) no fim de
   cada fragmento e testa a continuação em cada candidato, ordenando pelo custo de continuidade
   (decodificação válida + diferença de pixels na borda). Marcadores RST, quando existem,
   ressincronizam e barateiam muito a busca.
5. **Tamanho-alvo:** quando a fusão (§4) deu o tamanho exato do arquivo (INDX/USN), a busca fica
   muito mais restrita.
6. **Reivindicação:** quando um arquivo atinge L2/L3, seus clusters saem do pool, e nenhum
   cluster serve a dois arquivos.

Tudo roda com orçamento de tempo e de tentativas por arquivo (I4).

### 5.7 Conteúdo embutido

- **Miniatura EXIF** (no segmento APP1, nos primeiros ~64 KiB do JPEG): extraída separadamente.
  Se o resto da foto foi sobrescrito mas os primeiros clusters sobreviveram, ainda há uma prévia.
- **RAW** de câmera tem preview JPEG em tamanho grande embutido.

## 6. Reparo (`lazaro-repair`)

Princípio (I6): **nunca altera a cópia recuperada.** Gera `nome.reparado.ext` e um log do que
foi feito. Reparo não recria dado perdido: maximiza o aproveitável e torna o arquivo abrível.

| Formato | Situação | Técnica |
|---|---|---|
| JPEG | truncado ou com cauda zerada | decodifica até o último MCU válido; gera JPEG válido com o resto em cinza e um PNG da área decodificada |
| JPEG | cabeçalho perdido (só miolo) | **transplante de cabeçalho**: DQT/DHT/SOF/SOS de um arquivo de referência do mesmo aparelho (escolhido por EXIF Make/Model entre os recuperados, ou fornecido); testa dimensões candidatas |
| JPEG | corrupção no meio | ressincroniza no próximo RST; blocos ruins em cinza |
| JPEG | quase tudo perdido | miniatura EXIF como último recurso |
| PNG | CRC errado, mas o inflate funciona | corrige o CRC |
| PNG | chunk ancilar corrompido | remove o chunk |
| PNG | `IDAT` truncado | decodifica as linhas disponíveis e recodifica |
| ZIP / DOCX / XLSX / PPTX | diretório central perdido | reconstrói a partir dos cabeçalhos locais; descarta membros com CRC ruim; no OOXML garante `[Content_Types].xml` e as partes mínimas; como fallback, extrai o texto |
| PDF | xref quebrado | reconstrói o xref varrendo `n g obj`; refaz o trailer; como fallback, extrai texto e imagens dos streams |
| MP4/MOV (vídeo de celular) | `moov` ausente (gravação interrompida ou cauda perdida) | com um arquivo de referência do mesmo aparelho (a abordagem do `untrunc`), varre o `mdat` identificando unidades NAL H.264/H.265 e frames AAC e recria a tabela de amostras |
| SQLite | páginas danificadas | salvamento por página (b-tree, freelist); fase posterior |

## 7. Pontuação explicável

```
cobertura  = bytes em extents íntegros (Livre-com-dados, residente ou VSS) / tamanho do arquivo
f_valid    = { L3: 1.00, L2: 0.95, L1: 0.80, L0 ou sem validador: 0.60 }
f_consist  = 1 − penalidades (zeros inesperados, intrusão de outro tipo, conflito não resolvido)
score      = round(100 × cobertura × f_valid × f_consist)
```

| Categoria | Regra |
|---|---|
| Excelente | score ≥ 90 **e** L2 ou mais |
| Boa | 70–89 |
| Parcial | 30–69 |
| Só metadados | conteúdo < 30, mas nome, tamanho e datas conhecidos |
| Irrecuperável | nada aproveitável |

Os pesos são uma hipótese inicial, **calibrada contra o corpus com gabarito**
([04](04-testes-e-limites.md)). Cada pontuação vem com a explicação
montada a partir dos fatos, por exemplo:

> **72, Parcial.** Registro MFT apagado nº 84213 (seq. 7):
> `C:\Users\<você>\Pictures\viagem\IMG_2041.jpg`, 3,1 MB, apagado em 12/12/2026 21:14 (USN).
> 77% dos bytes estão em clusters livres e com dados; 7 clusters agora pertencem a
> `C:\Windows\Logs\CBS\CBS.log`. O JPEG decodifica até a linha 1840 de 3024 (L2 parcial).
> Miniatura EXIF íntegra.
