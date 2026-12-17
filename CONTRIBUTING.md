# Como contribuir

Relatos de defeito, testes em unidades diferentes, correções de texto e código são bem-vindos.

- [Regras que nenhuma mudança pode quebrar](#regras-que-nenhuma-mudança-pode-quebrar)
- [Relatar um defeito](#relatar-um-defeito)
- [Fluxo de trabalho](#fluxo-de-trabalho)
- [Regras de PR](#regras-de-pr)
- [Padrão do código](#padrão-do-código)
- [Testes](#testes)

## Regras que nenhuma mudança pode quebrar

O Lázaro roda como administrador no disco de alguém que já perdeu um arquivo. Um erro aqui pode
destruir o que a pessoa está tentando salvar.

1. **A origem é somente leitura.** Nada no projeto abre a unidade analisada para gravação.
2. **Só se grava o que o usuário mandar, onde ele mandar.** Sem log, cache ou arquivo temporário
   fora do destino.
3. **Gravar na mesma unidade nunca acontece em silêncio.**
4. **Nada é substituído.**
5. **O que vem do disco é entrada hostil.** Todo acesso confere limites, e nenhum dado lido pode
   derrubar o programa.
6. **Honestidade.** Um arquivo sem conteúdo nunca aparece como bom.

A explicação de cada uma está em [Arquitetura](docs/02-arquitetura.md). Um PR que quebra uma delas
não é aceito, por melhor que seja o resto.

## Relatar um defeito

Abra uma [issue](https://github.com/luannsr12/lazaro/issues/new/choose) e preencha o modelo. Antes:

- Veja em [Testes e limites](docs/04-testes-e-limites.md) se não é um limite conhecido.
- Cubra nomes de arquivos e pastas pessoais. As issues são públicas.
- Nunca anexe uma imagem de disco sua: ela contém tudo o que já passou por ali.

Se a falha permite gravar na unidade de origem, ganhar privilégios ou executar código a partir de um
disco preparado, não publique os detalhes. Abra uma issue dizendo só que achou uma falha de
segurança, e combinamos um canal reservado.

## Fluxo de trabalho

1. **Combine antes, se for grande.** Para recurso novo, formato novo ou mudança na arquitetura, abra
   uma issue primeiro. Correção pequena pode ir direto para o PR.
2. **Faça um fork** e crie um branch a partir da `main`:

   | Branch | Para |
   |---|---|
   | `corrige/nome-curto` | defeito |
   | `recurso/nome-curto` | algo novo |
   | `docs/nome-curto` | documentação |

3. **Programe e teste.** O [guia de desenvolvimento](docs/desenvolvimento.md) mostra como compilar e
   como criar discos de demonstração. Nunca teste uma mudança na unidade em que você guarda seus
   arquivos.
4. **Rode o que o CI roda:**

   ```powershell
   cargo fmt --all --check
   ```

   ```powershell
   cargo clippy --workspace --all-targets -- -D warnings
   ```

   ```powershell
   cargo test --workspace --release
   ```

5. **Abra o PR** para a `main` e preencha o modelo. Pode abrir como rascunho para conversar cedo.

### Mensagens de commit

Em português, no presente, dizendo o que a mudança faz: `Corrige o tamanho de arquivos esparsos`. Se
o motivo não for óbvio, explique no corpo, depois de uma linha em branco.

## Regras de PR

- **Um assunto por PR.** Correção e refatoração vão separadas.
- **Os três trabalhos do CI precisam passar:** Código e testes, Rust mínimo, Instalador e unidades
  reais.
- **Mudança de comportamento vem com teste** que falha sem ela.
- **Sem dependência externa nova** sem combinar antes. O projeto não tem nenhuma, e isso é
  proposital: o programa roda como administrador.
- **Diga o que não foi testado.** Faltar teste não impede o PR; esconder isso, sim.
- **Atualize a documentação** e a seção "Não lançado" do [histórico](CHANGELOG.md) quando algo muda
  para quem usa.
- **A descrição é sua responsabilidade.** Pode usar ferramentas de IA, mas leia, entenda e teste o
  que enviar.
- **Uma aprovação** do mantenedor e nenhuma conversa em aberto. O merge é feito com squash, então o
  título do PR vira a mensagem na `main`.

A revisão olha, nesta ordem: as seis regras lá de cima, se está correto, se há teste, se está
simples.

> Para quem mantém o repositório: [`.github/regras-da-main.json`](.github/regras-da-main.json) tem
> essas regras prontas. Importe em **Settings → Rules → Rulesets → New ruleset → Import a ruleset**.

## Padrão do código

- `cargo fmt` decide a formatação.
- Nomes no código em inglês; comentários, mensagens e testes em português, com acentos.
- Comentário explica o porquê, não repete o que a linha faz.
- Nos crates que leem disco, `unwrap`, `expect`, `panic` e indexação direta são proibidos pelo
  Clippy.
- Todo `unsafe` tem um comentário `SAFETY` dizendo por que é válido.
- Função nova do Windows no `lazaro-io` precisa ser de leitura. O teste `superficie_ffi` trava a
  lista.
- Texto que aparece para o usuário é curto, sem jargão, e diz o que fazer.

## Testes

Os testes não tocam em disco real: usam volumes sintéticos em memória. Para um caso novo de NTFS ou
FAT, monte o volume com `VolBuilder` ou `VolumeBuilder` (`testvol.rs` de cada crate). Para um
formato novo, inclua também o caso danificado e o caso cortado no meio.

Amostras em `crates/lazaro-carve/tests/amostras` precisam ser pequenas e criadas por você. Nada
baixado, nada pessoal.

## Licença das contribuições

O projeto usa a licença [MIT](LICENSE). Ao enviar um PR, você confirma que pode contribuir com
aquele código e concorda em publicá-lo sob a mesma licença.
