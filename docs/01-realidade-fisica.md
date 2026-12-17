# 01 — Realidade física da recuperação

> Recuperação de dados é limitada pela física do meio de armazenamento. Este documento descreve
> o que acontece com um arquivo apagado e o que sobrevive, para que as expectativas e as
> decisões de projeto tenham base física, não suposição.

## 1. Por que existe um teto

Nenhum software recupera bytes que o hardware não devolve mais. O teto é definido por três coisas:

1. **Sobrescrita.** Um cluster liberado foi realocado e gravado por outro arquivo.
2. **TRIM (SSD).** Ao apagar, o Windows avisa o SSD quais endereços ficaram livres. O SSD desfaz a
   ligação entre esses endereços e os chips, e a maioria passa a devolver zeros na leitura, na hora
   ou pouco depois. Pela interface do disco não existe caminho de software até os dados antigos:
   seria preciso ler os chips diretamente, em laboratório.
3. **Reuso de registros.** O registro do arquivo apagado é marcado como livre e pode ser
   reaproveitado pelo próximo arquivo criado no volume.

O que torna uma ferramenta melhor, então, não é "ler com mais força". É:

- explorar todas as fontes onde cópias ou restos sobrevivem;
- reconstruir quando os registros se perderam;
- dizer, com prova, o estado de cada arquivo.

## 2. O que o NTFS faz quando um arquivo é apagado

Exclusão definitiva (Shift+Del, ou o esvaziamento da Lixeira):

| # | Estrutura | O que muda | O que fica para trás |
|---|---|---|---|
| 1 | Registro no `$MFT` | A marca `IN_USE` (bit `0x0001` do campo em `0x16`) é zerada, e o número de sequência aumenta. | O registro inteiro: nomes, datas, tamanho, mapa de clusters, dados residentes. Fica até o registro ser reutilizado. Exceção: se o arquivo estava em centenas de pedaços, o mapa é zerado. |
| 2 | `$Bitmap` | Os bits dos clusters do arquivo vão para 0 (livres). | Os clusters em si: num HD, intactos até alguém gravar neles. |
| 3 | Índice `$I30` da pasta | A entrada é removida, e as seguintes são deslocadas. | Bytes antigos na sobra do bloco, com nome, tamanhos e datas. |
| 4 | `$UsnJrnl:$J` | Ganha um registro de exclusão. | Nome, pasta e momento exato. É um histórico circular. |
| 5 | `$LogFile` | Ganha as operações de liberação. | Imagens parciais de registros e índices, inclusive mapas zerados no `$MFT`. Também é um histórico circular. |
| 6 | SSD com TRIM | Os endereços liberados recebem TRIM. | Normalmente nada: a leitura volta zeros. |

Pela Lixeira: o arquivo é renomeado para `X:\$Recycle.Bin\<SID>\$R<id>.<ext>`, e um
`$I<id>.<ext>` guarda o caminho original, o tamanho e a data da exclusão. Esvaziar a Lixeira
executa a tabela acima sobre o `$R` e o `$I`. Como o `$I` é minúsculo, ele fica dentro do próprio
registro, então o caminho original sobrevive enquanto o registro sobreviver.

Em FAT e exFAT não há registro central. A entrada da pasta é marcada como apagada e continua lá. Em
FAT, o encadeamento dos pedaços é desfeito e precisa ser deduzido; em exFAT, arquivos contíguos
nem usam esse encadeamento.

## 3. O que sobrevive

| Evidência | SSD com TRIM | HD, pendrive ou cartão |
|---|---|---|
| Conteúdo guardado fora do registro (quase todo arquivo) | Provavelmente zerado em pouco tempo | Intacto até ser sobrescrito |
| Registro (nome, tamanho, datas, mapa) | Sobrevive até ser reutilizado. Na unidade do Windows, que cria e apaga arquivos o tempo todo, vai de horas a semanas | Sobrevive enquanto a unidade não receber arquivos novos |
| Arquivos minúsculos (até cerca de 700 bytes), guardados dentro do registro NTFS | Sobrevivem junto com o registro, que não sofre TRIM | Idem |
| `$I` da Lixeira (caminho original e data) | Sobrevive junto com o registro | Idem |
| Cópias de sombra (Versões Anteriores) | Só se a Proteção do Sistema estava ligada. Uma cópia anterior à exclusão é a melhor fonte possível: o arquivo inteiro | Raramente existem em disco externo |

Num SSD com TRIM, o conteúdo apagado tende a voltar zerado, e nenhum software contorna isso. O que
costuma sobreviver são os nomes, as datas, os tamanhos e os arquivos minúsculos. Num HD, a chance
depende só de o espaço ter sido reaproveitado ou não. O Lázaro não presume: lê, arquivo por
arquivo, e mostra.

Para conferir se o TRIM está ligado (0 quer dizer ligado):

```powershell
fsutil behavior query DisableDeleteNotify
```

## 4. Operação com o disco em uso

A unidade de origem continua em uso normal durante a análise e a recuperação:

| Fato | Tratamento |
|---|---|
| O Windows continua gravando enquanto o Lázaro lê | A leitura não assume que os registros e o mapa de espaço livre combinam. Divergências são marcadas, não tratadas como erro fatal. |
| Cada gravação pode ocupar o espaço de um apagado | O Lázaro não grava nada por conta própria: os resultados ficam na memória. |
| O espaço pode ser ocupado entre a análise e a recuperação | O mapa de espaço livre é relido na hora de recuperar, e o que mudou vira aviso. |
| Recuperar para a mesma unidade | Permitido com confirmação. Tudo o que foi selecionado é lido para a memória antes da primeira gravação. |
| BitLocker | A unidade desbloqueada é lida já decifrada. Um disco inteiro, lido por fora da unidade, aparece cifrado. |

### O que aumenta as chances

- Não instale nem copie coisas grandes na unidade até recuperar.
- Pause a otimização agendada (Otimizar Unidades) e o Sensor de Armazenamento.
- Não rode `chkdsk /f` nessa unidade.
- Confira as outras cópias: lixeiras de serviços de nuvem, backups, e-mail, outros aparelhos.
