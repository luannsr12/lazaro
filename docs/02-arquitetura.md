# 02 — Arquitetura

Descreve o que existe na versão 1.0. O que ficou de fora está em
[04](04-testes-e-limites.md).

## 1. Regras que nenhuma mudança pode quebrar

1. **A origem é somente leitura.** A unidade é aberta com `GENERIC_READ`; logo depois o programa
   consulta os direitos que o Windows concedeu e desiste se houver qualquer direito de escrita.
   O crate que abre a origem (`lazaro-io`) não declara `WriteFile`, e um teste trava a lista dos
   códigos de controle (IOCTL/FSCTL) que ele pode usar.
2. **Só se grava o que o usuário mandar, onde ele mandar.** A análise fica em memória: sem
   catálogo, sem log, sem arquivo temporário fora do destino.
3. **Mesma unidade nunca em silêncio.** Se o destino fica na unidade analisada, é preciso
   confirmar, e tudo o que foi selecionado é lido para a memória antes do primeiro byte gravado.
   Se não couber na memória, a gravação é recusada com o motivo.
4. **Nada é substituído.** Se o nome já existe, o arquivo novo ganha um número. Uma gravação
   interrompida não deixa rastro.
5. **O que vem do disco é entrada hostil.** Todo acesso a bytes confere limites, todo tamanho
   lido é limitado antes de reservar memória, e ciclos são detectados. Os crates de leitura
   proíbem `unwrap`, `expect`, `panic` e indexação direta.
6. **Honestidade.** "Ótima" só aparece quando o espaço está livre, tem dados e o começo é o do
   tipo esperado. Um arquivo que só tem zeros nunca é gravado como se fosse bom.

## 2. Crates

| Crate | Papel |
|---|---|
| `lazaro-core` | Leitura de bytes com limites, fontes de blocos, datas, assinaturas de tipo. |
| `lazaro-io` | Windows: lista e abre unidades, discos, partições sem letra, cópias de sombra e imagens. Só leitura. |
| `lazaro-ntfs` | NTFS: `$MFT` e `$MFTMirr`, atributos, mapas de clusters, compressão, Lixeira, sobras dos índices de pasta, registros auxiliares órfãos. |
| `lazaro-fat` | FAT12, FAT16, FAT32 e exFAT: entradas apagadas, pastas órfãs, mapa de clusters, remontagem de cadeias apagadas. |
| `lazaro-carve` | Reconhece arquivos pelo conteúdo, percorrendo a estrutura de cada formato até o fim. |
| `lazaro-app` | O motor: junta as fontes em pastas, condição, filtros, pesquisa, leitura, exportação. Igual para a janela e o comando. |
| `lazaro-sink` | O único que grava: arquivo, ZIP (ZIP64) e conferência do que foi gravado. |
| `lazaro-gui` | Janela Win32 nativa. |
| `lazaro-cli` | Comando `lazaro`. |

Não há dependências externas. Os crates de leitura não chamam o Windows e são testados com
discos sintéticos em memória.

## 3. Análise rápida

1. **Abrir.** Reconhece o sistema de arquivos. Num disco inteiro, lê a tabela de partições (MBR e
   GPT) e analisa cada uma.
2. **Registros.** Lê o `$MFT` inteiro (NTFS) ou percorre as pastas (FAT/exFAT).
3. **Índices.** Procura nomes nas sobras dos índices de pasta: arquivos cujo registro já foi
   reutilizado.
4. **Pastas.** Monta a árvore, inclusive com pastas apagadas e órfãs.
5. **Conferência.** Lê amostras de cada arquivo apagado e classifica:

| Condição | Quer dizer |
|---|---|
| Ótima | espaço livre, com dados, e o começo é o do tipo esperado |
| Boa | espaço livre e com dados; o tipo não tem assinatura para conferir |
| Parcial | parte do espaço já foi ocupada ou zerada |
| Duvidosa | há dados, mas o começo não é o do tipo esperado |
| Zerado | o espaço só tem zeros (num SSD, efeito do TRIM) |
| Sobrescrito | outro arquivo ocupou todo o espaço |
| Só o nome | o nome restou na pasta; o registro não |

### Arquivos grandes e fragmentados no NTFS

O mapa de clusters de um arquivo costuma caber no registro dele, mesmo com vários gigabytes: o que
pesa é o número de pedaços, não o tamanho. Ao apagar, o NTFS deixa esse mapa no lugar.

Quando os pedaços passam de umas duas centenas, o mapa é dividido em **registros auxiliares**, e o
principal guarda só a lista deles. Nesse caso o Windows esvazia os auxiliares ao apagar (conferido
nas versões 20348 e 26100), e o arquivo volta como "Só o nome", com o tamanho tirado do índice da
pasta.

Os auxiliares às vezes sobrevivem, por exemplo quando o `chkdsk` descarta um registro danificado. O
Lázaro agrupa os que sobraram pelo registro a que pertenciam, remonta o mapa e mostra a origem como
"registros auxiliares".

## 4. Análise profunda

Varre o espaço livre (ou a unidade toda, se não há sistema de arquivos), bloco a bloco:

- **Conteúdo.** Cada formato tem um examinador que percorre a estrutura, descobre o tamanho real e
  diz se o arquivo está completo. Reconhecer só o cabeçalho não basta.
- **Cruzamento.** Se o conteúdo começa onde um arquivo conhecido começava, confirma esse arquivo.
  Se tem o tamanho exato e o formato de um único nome perdido, o nome volta.
- **Formatação anterior.** Registros NTFS achados no espaço livre são lidos e devolvem nomes e
  pastas de antes da formatação, desde que o conteúdo ainda exista.

## 5. Recuperação

1. Relê o mapa de espaço livre da unidade: o que foi ocupado depois da análise vira aviso.
2. Lê o conteúdo, e grava com um nome provisório no destino.
3. Sincroniza, relê do disco sem cache e compara o CRC-32 de cada trecho.
4. Só então o arquivo recebe o nome final.

Um arquivo sai como ele mesmo. Vários, ou uma pasta, saem num ZIP sem compressão (ZIP64 quando
passa de 4 GB), com a árvore de pastas e as datas originais. Há também a opção de gravar soltos.

## 6. Janela

- A thread da janela nunca lê disco: análise, prévias e gravação rodam em outras threads e
  avisam por mensagens.
- A lista é virtual e aguenta centenas de milhares de linhas.
- Nenhum empréstimo do estado atravessa uma chamada ao Windows que possa voltar para a janela.
- Um defeito interno numa resposta ao Windows vira o comportamento padrão, não um encerramento.
- A permissão de administrador só é pedida quando o usuário manda analisar uma unidade.
