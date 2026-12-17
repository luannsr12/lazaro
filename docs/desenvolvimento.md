# Desenvolvimento

## Preparar

- Windows 10 ou 11 de 64 bits.
- [Rust](https://rustup.rs) estável, com o alvo `x86_64-pc-windows-msvc` e as ferramentas de C++ do
  Visual Studio. A versão mínima está em `rust-version`, no `Cargo.toml`.
- [Inno Setup](https://jrsoftware.org/isdl.php) 6.3 ou mais novo, só para gerar o instalador.

O projeto não tem dependências externas: `cargo build` não baixa nada.

## Compilar e rodar

```powershell
cargo run --release -p lazaro-gui
```

```powershell
cargo run --release -p lazaro-cli -- ajuda
```

`.cargo/config.toml` embute o runtime do Visual C++ nos executáveis. Não remova: sem isso, o Lázaro
não abre num Windows recém-instalado.

## Onde fica cada coisa

| Caminho | Conteúdo |
|---|---|
| `crates/lazaro-core` | leitura de bytes com limites, datas, assinaturas |
| `crates/lazaro-io` | acesso às unidades pelo Windows, só leitura |
| `crates/lazaro-ntfs`, `crates/lazaro-fat` | sistemas de arquivos |
| `crates/lazaro-carve` | reconhecimento de arquivos pelo conteúdo |
| `crates/lazaro-app` | o motor: análise, pastas, filtros, exportação |
| `crates/lazaro-sink` | o único que grava |
| `crates/lazaro-gui`, `crates/lazaro-cli` | a janela e o comando |
| `instalador` | Inno Setup, geração e teste do pacote |
| `testes` | teste com unidades formatadas pelo Windows |
| `recursos` | ícone e informações de versão |

[Arquitetura](02-arquitetura.md) explica como as partes se encaixam.

## Testar sem tocar em disco nenhum

Crie um disco de demonstração a partir de uma pasta com alguns arquivos e abra no Lázaro em **Abrir
imagem de disco…**. Todos os arquivos aparecem como apagados. Ler uma imagem não pede administrador.

Um disco NTFS, com arquivos zerados, sobrescritos e fotos sem registro:

```powershell
cargo run -p lazaro-app --example disco_demo -- PASTA demo.img
```

Um cartão com duas partições, exFAT e FAT32:

```powershell
cargo run -p lazaro-app --example cartao_demo -- PASTA cartao.img
```

Um volume com muitos arquivos, para medir desempenho:

```powershell
cargo run --release -p lazaro-app --example escala -- 250000 escala.img
```

## Testes

| Comando | O que confere |
|---|---|
| `cargo test --workspace --release` | tudo, com volumes sintéticos em memória |
| `cargo test --release -p lazaro-carve -- --ignored` | dois testes demorados da busca por conteúdo |
| `cargo run --release -p lazaro-carve --example validar -- PASTA` | os leitores de formato contra arquivos reais, só lendo |
| `.\testes\unidades-reais.ps1` | apaga e recupera em NTFS, FAT32 e exFAT formatados pelo Windows |

O último precisa de administrador, cria discos virtuais e grava cerca de 1 GB na pasta temporária.
Prefira deixar para o CI.

## Gerar o instalador

```powershell
powershell -ExecutionPolicy Bypass -File .\instalador\gerar.ps1
```

O resultado vai para `dist`: o instalador, a versão portátil e o `SHA256SUMS.txt`.

`instalador\testar.ps1` instala de verdade, abre a janela e desinstala. Foi feito para a máquina
descartável do CI.

## O que roda no GitHub

| Workflow | Quando | O que faz |
|---|---|---|
| [CI](../.github/workflows/ci.yml) | todo PR e todo push na `main` | formatação, Clippy, testes, versão mínima do Rust, instalador e unidades reais |
| [Lançamento](../.github/workflows/lancamento.yml) | tag `vX.Y.Z` | confere a versão, roda o CI inteiro e publica os arquivos |

O pacote de cada execução do CI fica disponível por 14 dias na página da execução.

## Publicar uma versão

1. Num PR, mude `version` no `Cargo.toml`, rode `cargo check` para atualizar o `Cargo.lock` e troque
   "Não lançado" pela versão e a data no `CHANGELOG.md`. A seção vira o texto do lançamento.
2. Depois do merge, crie a tag na `main`:

   ```powershell
   git tag -a v1.0.1 -m "Lázaro 1.0.1"
   ```

   ```powershell
   git push origin v1.0.1
   ```

3. O workflow para se a tag, o `Cargo.toml` e o `CHANGELOG.md` não disserem a mesma versão, ou se
   qualquer teste falhar. Os arquivos publicados são sempre os que o próprio workflow compilou e
   testou.

Não reaproveite uma tag publicada. Se algo saiu errado, publique a próxima.
