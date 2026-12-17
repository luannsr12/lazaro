# 04 — Testes e limites

Situação da versão 1.0.0.

## O que os testes cobrem

`cargo test --workspace` roda tudo, sem administrador e sem tocar em disco real: as origens são
discos sintéticos em memória ou imagens temporárias.

| Área | Coberto |
|---|---|
| NTFS | registros apagados, fragmentados, esparsos, comprimidos, lista de atributos, Lixeira, órfãos, nomes nas sobras dos índices, mapa de arquivo grande sem o registro principal |
| FAT e exFAT | os quatro formatos, pastas apagadas, nomes longos, cadeias apagadas, cópia do setor de inicialização |
| Análise profunda | conteúdo sem registro, nome sem conteúdo, NTFS formatado por cima, disco sem formato, vídeo de mais de 4 GB com e sem registro |
| Exportação | arquivo idêntico ao original, ZIP com pastas, reconhecer destino na unidade de origem, cancelamento |
| Janela | abrir, navegar, pesquisar, filtrar, prévia, recuperar um arquivo e uma pasta, parar e fechar no meio de uma varredura (dirigida por um roteiro, com imagens) |
| Entrada hostil | dados aleatórios e arquivos danificados em todos os formatos, sem travar nem cair |
| Linha de comando | o executável de ponta a ponta numa imagem, conferindo que ela não muda |

### Busca por conteúdo com arquivos reais

O exemplo `validar` do `lazaro-carve` usa arquivos do próprio Windows e dos programas
instalados, só lendo.

**Num disco montado em memória** (2,7 GB, um em cada seis arquivos partido em dois por uma área
ocupada), comparando o conteúdo byte a byte:

| Resultado | Arquivos |
|---|---|
| Idênticos, inteiros no disco | 1.850 |
| Idênticos, partidos em dois | 272 |
| Com tamanho diferente do original | 4 |
| Não achados | 0 |
| Achados dentro de outros (DLL num instalador, por exemplo) | 11 |

Os 4 diferentes são três executáveis com dados colados no fim e um PNG com sobra depois do fim.

**Um a um**, comparando o tamanho: 24.480 exatos, 17 diferentes e 4 não reconhecidos (dois VHD de
tamanho fixo, um executável e um arquivo de texto com extensão `.pot`).

Nem todo formato passou por arquivos reais:

| Conferido com | Formatos |
|---|---|
| Arquivos reais | EXE, DLL, PNG, JPEG, GIF, WebP, BMP, ICO, MSI, DOC, fontes, WAV, MIDI, CAB, GZ, TAR, ZIP, DOCX, MP4, M4A, WebM, RTF, PDF, SQLite, ISO, VHDX, WIM |
| Amostras criadas no Windows | MP3, FLAC, WMA, WMV, AVI, 7z, TIFF |
| Arquivos sintéticos | MKV, FLV, MPEG, Opus, PSD, HEIC, CR2, CR3, RAR, PST, atalhos |
| Nenhum teste próprio | NEF, ARW, DNG, XLS, PPT, MSG, XLSX, PPTX, ODF, APK |

Os últimos usam o mesmo leitor de um formato testado (TIFF, OLE ou ZIP).

### Desempenho medido

| Medida | Resultado |
|---|---|
| Analisar 250.000 arquivos apagados (exFAT, em memória) | 0,6 s |
| Pesquisar entre eles | menos de 0,1 s |
| Ordenar por qualquer coluna | menos de 0,3 s |

Num disco real, quem manda no tempo é a leitura.

## O que não foi testado

- **Unidades reais ao vivo.** Ler uma unidade exige administrador, e só quem usa o computador
  pode dar essa permissão. O caminho de abertura, o pedido de permissão e a leitura do mapa de
  espaço livre do Windows ainda não rodaram numa unidade de verdade nesta versão.
- **Pendrives e cartões físicos.** FAT e exFAT foram testados com imagens.
- **Cópias de sombra.** Nenhum computador usado nos testes tinha uma.
- **Comparação com outras ferramentas** na mesma imagem.

## Limites conhecidos

- **TRIM.** Num SSD, o conteúdo apagado costuma virar zeros em pouco tempo. Não há como ler.
- **Arquivo sem registro e em pedaços.** A busca por conteúdo junta pedaços que estão em ordem,
  separados por áreas ocupadas. Dois arquivos apagados misturados um no outro, ou pedaços fora
  de ordem, não voltam.
- **Formatos que não marcam o fim** (BMP, SQLite, VHDX, MPEG, WAV simples, parte dos MP3 e ICO) saem
  com o tamanho declarado no cabeçalho e aparecem como "Boa", não "Ótima".
- **Executável com dados colados no fim** e sem assinatura digital sai sem esses dados.
- **Formatos sem assinatura** (texto puro, CSV) só voltam pelo registro do sistema de arquivos.
- **FAT12/16/32.** Ao apagar, o Windows destrói a primeira letra dos nomes curtos: `FOTO.JPG`
  volta como `_OTO.JPG`. O encadeamento dos pedaços também se perde e é deduzido.
- **Arquivos cifrados (EFS)** não são decifrados.
- **ext4, APFS, HFS+, ReFS, Btrfs:** sem nomes nem pastas; só a análise profunda.
- **RAID por software, espaços de armazenamento e discos com defeito físico** ficam de fora. Um
  disco que faz barulho ou desconecta sozinho deve ir para um laboratório, desligado.
- **Reparo** de arquivos danificados não existe nesta versão: um arquivo parcial sai como está.
