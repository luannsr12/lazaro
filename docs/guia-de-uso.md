# Guia de uso

- [Antes de começar](#antes-de-começar)
- [Escolher a unidade e a análise](#escolher-a-unidade-e-a-análise)
- [Achar o arquivo](#achar-o-arquivo)
- [O que cada condição quer dizer](#o-que-cada-condição-quer-dizer)
- [Recuperar](#recuperar)
- [Linha de comando](#linha-de-comando)
- [Problemas comuns](#problemas-comuns)

## Antes de começar

**Pare de usar a unidade onde o arquivo estava.** Apagar um arquivo só libera o espaço dele. O
conteúdo fica lá até outra gravação ocupar o lugar, e baixar, instalar ou copiar qualquer coisa
pode ser essa gravação.

| Onde o arquivo estava | O que fazer |
|---|---|
| Na unidade C: | Use a versão portátil num pendrive. Não instale o Lázaro agora. |
| Em outro disco, pendrive ou cartão | Instale normalmente ou use a versão portátil. |
| Num disco que faz barulho ou desconecta sozinho | Desligue e procure um laboratório. Cada leitura pode piorar o defeito. |

Se a unidade é um SSD, leia também [o que o TRIM faz](01-realidade-fisica.md): é o motivo mais
comum de um arquivo aparecer na lista sem conteúdo.

## Escolher a unidade e a análise

A tela inicial mostra três grupos:

- **Unidades:** as que têm letra, como C: e D:.
- **Cópias de sombra:** versões anteriores que o Windows guardou, quando existem. Uma cópia feita
  antes da exclusão é a melhor fonte possível, porque o arquivo está inteiro nela.
- **Discos inteiros e partições sem letra:** para partições perdidas ou formatadas.

**Abrir imagem de disco…** lê um arquivo `.img`, `.dd` ou `.raw` em vez de uma unidade.

| Análise | O que faz | Quando usar |
|---|---|---|
| Rápida | Lê os registros do disco e confere o que sobrou de cada arquivo apagado. Leva poucos minutos. | Sempre primeiro. Devolve nomes, pastas e datas. |
| Profunda | Faz a rápida e depois varre todo o espaço livre atrás de arquivos pelo conteúdo. Pode levar horas. | Quando a rápida não achou, ou a unidade foi formatada. |

Ao clicar em **Analisar**, o Windows pede permissão de administrador: ler o que foi apagado exige
acesso direto ao disco. A unidade é aberta só para leitura.

A análise profunda também pode ser iniciada depois da rápida, pelo botão no alto da lista. Dá para
navegar e ver o que já apareceu enquanto ela roda. Se você parar no meio, o que foi achado fica.

## Achar o arquivo

![Miniaturas, prévia e detalhes de fotos apagadas](imagens/miniaturas.png)

- **Pastas** (à esquerda) mostra a árvore original. O número ao lado é a quantidade de arquivos que
  passam nos filtros.
- **Tipos** agrupa por imagens, vídeos, áudio, documentos, compactados, programas e outros.
- **Encontrados pelo conteúdo** é a pasta onde ficam os arquivos que perderam o nome e o lugar.
- Os botões à direita dos filtros trocam entre lista e miniaturas e mostram ou escondem a prévia.

### Filtros

| Filtro | Opções |
|---|---|
| Tipo | um ou mais grupos de arquivo |
| Tamanho | de "até 100 KB" a "mais de 2 GB" |
| Data | de "últimas 24 horas" a "há mais de 3 anos" (data de modificação) |
| Com conteúdo | com conteúdo para recuperar, só ótima ou boa, perdidos, tudo |
| Origem | qualquer, passaram pela Lixeira, com o nome original, achados pelo conteúdo |

Por padrão a lista só mostra o que ainda tem conteúdo. Para ver também o que se perdeu, clique em
**Com conteúdo** e escolha **Tudo** ou **Perdidos**. O botão passa a mostrar a escolha atual.

### Pesquisa

A pesquisa ignora acentos e maiúsculas.

| Digite | Encontra |
|---|---|
| `ferias praia` | nomes com as duas palavras |
| `*.mp4` | nomes que terminam em .mp4 |
| `"minha foto"` | a frase exata |
| `praia -10` | nomes com "praia" e sem "10" |

### Teclado

| Tecla | Ação |
|---|---|
| Enter | abre a pasta |
| Backspace ou Alt+↑ | pasta acima |
| Alt+← e Alt+→ | voltar e avançar |
| Ctrl+F | pesquisar |
| Ctrl+A | selecionar tudo |
| Ctrl+S | recuperar a seleção |
| F5 | analisar de novo |

## O que cada condição quer dizer

| Condição | Quer dizer | Vale recuperar? |
|---|---|---|
| Ótima | O espaço está livre, tem dados e o começo é o esperado para o tipo | Sim |
| Boa | O espaço está livre e tem dados, mas o tipo não tem assinatura para conferir | Sim |
| Parcial | Parte do espaço já foi ocupada ou zerada | Tente; pode abrir com defeitos |
| Duvidosa | Há dados no lugar, mas não parecem ser deste arquivo | Raramente |
| Zerado | O espaço só tem zeros. Num SSD, é efeito do TRIM | Não há o que recuperar |
| Sobrescrito | Outro arquivo ocupou todo o espaço | Não há o que recuperar |
| Só o nome | O nome ficou na pasta, mas o registro que dizia onde estava o conteúdo se perdeu | Tente a análise profunda |

**Entenda o resultado**, no alto da lista, resume quantos arquivos caíram em cada caso.

## Recuperar

1. Selecione. Ctrl e Shift funcionam como no Explorer, e uma pasta leva tudo o que está dentro dela
   e passa nos filtros.
2. Clique em **Recuperar…** e escolha onde gravar.
   - Um arquivo sai como ele mesmo.
   - Vários arquivos ou uma pasta saem num único ZIP, com a árvore de pastas e as datas originais.
   - Para gravar os arquivos soltos, use a seta ao lado do botão.
3. O Lázaro grava, relê o que gravou e compara com o que saiu da origem.

Grave em **outra unidade**. Se o destino for a unidade analisada, o Lázaro avisa e pede
confirmação. Se você confirmar, ele lê tudo para a memória antes de gravar o primeiro byte; se não
couber na memória livre, ele recusa.

Um arquivo que já existe no destino nunca é substituído: o novo ganha um número no nome.

> "Conferido" quer dizer que o arquivo gravado é igual ao que foi lido do disco. Se o conteúdo já
> estava danificado na origem, ele continua danificado. Abra e veja.

## Linha de comando

`lazaro.exe` usa o mesmo motor da janela. Abra um terminal **como administrador**:

```powershell
& "$env:ProgramFiles\Lazaro\lazaro.exe" unidades
```

Na versão portátil, use `.\lazaro.exe` na pasta em que você extraiu o ZIP. Ler uma imagem de disco
não exige administrador.

### Comandos

| Comando | O que faz |
|---|---|
| `lazaro unidades` | lista unidades, discos, partições sem letra e cópias de sombra |
| `lazaro analisar ORIGEM` | procura arquivos apagados e mostra a lista |
| `lazaro ver ORIGEM --id ID` | mostra os detalhes de um arquivo e o que esperar dele |
| `lazaro recuperar ORIGEM --para PASTA` | recupera por `--id` ou por filtros |
| `lazaro ajuda` | lista todas as opções |

`ORIGEM` é uma letra (`C:`), um disco (`\\.\PhysicalDrive1`) ou o caminho de uma imagem.

### Opções

| Opção | Efeito |
|---|---|
| `--profunda` | faz também a análise profunda |
| `--nome TEXTO` | pesquisa pelo nome, com as mesmas regras da janela |
| `--tipo LISTA` | `imagem`, `video`, `audio`, `documento`, `compactado`, `programa`, `outro` |
| `--ext EXT` | só uma extensão |
| `--min T`, `--max T` | tamanho, como `500KB` ou `2GB` |
| `--depois D`, `--antes D` | data de modificação, como `2026-01-31` |
| `--melhores`, `--perdidos`, `--tudo` | filtram pela condição |
| `--existentes` | inclui os arquivos que não foram apagados |
| `--ordem CAMPO` | `tamanho` (padrão), `nome`, `data`, `tipo` ou `condicao` |
| `--limite N` | linhas mostradas (padrão 100; 0 mostra todas) |
| `--solto` | grava os arquivos soltos, sem ZIP |
| `--mesma-unidade` | permite gravar na unidade analisada |
| `--sim` | não pergunta antes de gravar |

### Exemplos

Os vídeos de mais de 2 GB que havia em C:, com ou sem conteúdo:

```powershell
.\lazaro.exe analisar C: --tipo video --min 2GB --tudo
```

Recuperar um deles pelo identificador que apareceu na lista:

```powershell
.\lazaro.exe recuperar C: --id p0-m41 --para E:\Recuperados
```

Todas as fotos em bom estado de um cartão, procurando também pelo conteúdo:

```powershell
.\lazaro.exe recuperar F: --profunda --tipo imagem --melhores --para E:\Fotos
```

## Problemas comuns

**O Windows diz que protegeu o computador.** O instalador ainda não tem assinatura digital, que é
paga. Clique em **Mais informações** e em **Executar assim mesmo**. Antes, confira se o arquivo é
o que foi publicado: a soma abaixo tem de ser igual à do `SHA256SUMS.txt` da mesma versão.

```powershell
Get-FileHash .\Lazaro-1.0.0-instalador.exe
```

**O arquivo aparece como "Zerado".** O nome sobreviveu e o conteúdo não. Num
SSD isso costuma ser o TRIM, e não há volta por software. Procure outra cópia: backup, nuvem,
e-mail, outro aparelho.

**O arquivo aparece como "Só o nome", com o tamanho certo.** O mapa que dizia onde estavam os
pedaços se perdeu. Em NTFS isso é esperado quando o arquivo estava em centenas de pedaços, o que é
comum em discos quase cheios. A análise profunda ainda pode achar partes dele.

**O arquivo não aparece.** Nesta ordem: limpe os filtros, troque **Com conteúdo** por **Tudo**, pesquise
por parte do nome e rode a análise profunda. O registro de um arquivo apagado é reaproveitado com
o tempo. Quando isso acontece, só a busca pelo conteúdo pode achá-lo, e ele volta sem o nome.

**O nome começa com `_`.** Em FAT, apagar um arquivo destrói a primeira letra dos nomes curtos.

**A análise profunda achou muitos arquivos sem nome.** Use os filtros de tipo e de tamanho e as
miniaturas. Nomes só existem nos registros do disco, não dentro dos arquivos.

**O arquivo recuperado não abre.** Veja a condição: parcial e duvidosa são suspeitas. Esta versão
não repara arquivos danificados.
