<p align="center"><img src="recursos/lazaro.png" width="112" alt=""></p>

<h1 align="center">Lázaro</h1>

<p align="center">Recupera arquivos apagados no Windows: SSDs, HDs, pendrives, cartões de memória e imagens de disco.</p>

<p align="center">
  <a href="https://github.com/luannsr12/lazaro/releases/latest"><b>Baixar</b></a> ·
  <a href="docs/guia-de-uso.md">Guia de uso</a> ·
  <a href="CONTRIBUTING.md">Contribuir</a>
</p>

<p align="center">
  <a href="https://github.com/luannsr12/lazaro/actions/workflows/ci.yml"><img src="https://github.com/luannsr12/lazaro/actions/workflows/ci.yml/badge.svg?branch=main" alt="Situação dos testes"></a>
</p>

![A janela do Lázaro com fotos apagadas em miniatura, a prévia e os detalhes](docs/imagens/miniaturas.png)

> [!IMPORTANT]
> **Perdeu um arquivo agora?** Pare de usar a unidade onde ele estava: cada gravação pode ocupar o
> espaço dele. Se ele estava em C:, não instale o Lázaro. Baixe a **versão portátil** num pendrive e
> abra por lá.

## O que é

Quando você apaga um arquivo e esvazia a Lixeira, o Windows só marca o espaço como livre. O nome, as
datas e o conteúdo continuam no disco até outro arquivo ocupar o lugar. O Lázaro lê o disco
diretamente, acha esses restos, mostra em que estado estão e grava só o que você escolher.

## O que ele faz

- **Mostra as pastas como eram**, navegáveis como no Explorer, com ícones, miniaturas, prévia de
  imagens e detalhes de cada arquivo.
- **Lê o conteúdo antes de prometer.** Cada arquivo recebe uma condição: ótima, boa, parcial,
  duvidosa, zerado, sobrescrito ou só o nome.
- **Procura de dois jeitos.** A análise rápida lê os registros do disco e leva poucos minutos. A
  profunda varre o espaço livre inteiro e reconhece arquivos pelo conteúdo, mesmo sem registro ou
  depois de uma formatação.
- **Remonta arquivos grandes do NTFS** cujo registro principal se perdeu, a partir dos registros
  auxiliares que sobraram.
- **Filtra e pesquisa** por tipo, tamanho, data, condição, origem e nome, sem esperar.
- **Confere o que gravou.** Um arquivo sai como ele mesmo; vários saem num ZIP com as pastas e as
  datas originais. Tudo é relido e comparado depois de gravado.

## Instalar

Na página de [lançamentos](https://github.com/luannsr12/lazaro/releases/latest):

| Arquivo | Para quem |
|---|---|
| `Lazaro-…-instalador.exe` | Instala em Arquivos de Programas, com atalho e desinstalação. |
| `Lazaro-…-portatil.zip` | Não instala nada. Use se o arquivo perdido estava em C:. |
| `SHA256SUMS.txt` | Somas para conferir o que você baixou. |

Precisa do Windows 10 ou 11 de 64 bits. O instalador ainda não tem assinatura digital, então o
Windows pode mostrar um aviso: clique em **Mais informações** e em **Executar assim mesmo**.

## Usar

1. **Escolha a unidade** e o tipo de análise. O Windows pede permissão de administrador, porque ler o
   que foi apagado exige acesso direto ao disco.
2. **Ache o arquivo** pelas pastas, pelos tipos, pela pesquisa ou pelos filtros.
3. **Clique em Recuperar** e grave em outra unidade.

Há também uma linha de comando com o mesmo motor:

```powershell
.\lazaro.exe analisar C: --tipo video --min 2GB --tudo
```

O [guia de uso](docs/guia-de-uso.md) explica os filtros, a pesquisa, os atalhos, cada condição, todas
as opções do comando e os problemas comuns.

## O que dá e o que não dá para recuperar

- **SSD com TRIM**, o padrão do Windows 10 e 11: pouco depois de apagar, o Windows avisa o SSD, que
  passa a devolver zeros naquele espaço. **Nenhum programa lê o conteúdo depois disso.** O Lázaro
  mostra esses arquivos como "Zerado" em vez de fingir que estão bons.
- **HD, pendrive e cartão:** o conteúdo fica até outro arquivo ocupar o espaço.
- **Nome e conteúdo se perdem separados.** O registro pode ser reutilizado e o conteúdo continuar lá,
  e o contrário também acontece.

| Sistema de arquivos | O que volta |
|---|---|
| NTFS, FAT12, FAT16, FAT32, exFAT | Nomes, pastas, datas e conteúdo |
| Qualquer outro, ou sem formato | Arquivos reconhecidos pelo conteúdo, sem o nome original |

| Tipo | Formatos reconhecidos pelo conteúdo |
|---|---|
| Imagens | JPEG, PNG, GIF, BMP, WebP, TIFF, HEIC, AVIF, PSD, ICO e fotos cruas de câmeras |
| Vídeos | MP4, MOV, 3GP, MKV, WebM, AVI, WMV, FLV, MPEG e TS |
| Áudio | MP3, M4A, WAV, FLAC, OGG, Opus, WMA e MIDI |
| Documentos | PDF, Word, Excel, PowerPoint, OpenDocument, EPUB e RTF |
| Compactados e discos | ZIP, RAR, 7z, GZ, TAR, CAB, ISO, VHD dinâmico, VHDX e WIM |
| Outros | EXE, DLL, MSI, SQLite, PST, atalhos e fontes |

Os limites conhecidos e o que cada teste cobre estão em
[Testes e limites](docs/04-testes-e-limites.md).

## Segurança

- A unidade analisada é aberta só para leitura, e o programa confere isso ao abrir.
- A análise fica na memória. Nada é gravado até você mandar recuperar.
- Gravar na mesma unidade pede confirmação; nesse caso, tudo é lido para a memória antes.
- Nenhum arquivo existente é substituído.
- O Lázaro não usa a internet e não coleta nada.

## Rodar a partir do código

Precisa do [Rust](https://rustup.rs) estável com as ferramentas de C++ do Visual Studio. Não há
dependências externas.

```powershell
git clone https://github.com/luannsr12/lazaro.git
```

```powershell
cd lazaro
```

```powershell
cargo run --release -p lazaro-gui
```

O [guia de desenvolvimento](docs/desenvolvimento.md) mostra como testar sem tocar em disco nenhum,
gerar o instalador e publicar uma versão.

## Documentação

| Documento | Conteúdo |
|---|---|
| [Guia de uso](docs/guia-de-uso.md) | A janela, a linha de comando e os problemas comuns |
| [Contribuir](CONTRIBUTING.md) | Fluxo de trabalho, regras de PR e padrão do código |
| [Desenvolvimento](docs/desenvolvimento.md) | Compilar, testar, gerar o instalador e publicar |
| [01 Realidade física](docs/01-realidade-fisica.md) | O que o Windows e o SSD fazem com um arquivo apagado |
| [02 Arquitetura](docs/02-arquitetura.md) | Regras que não podem ser quebradas, crates, análise e recuperação |
| [03 Mecanismos](docs/03-mecanismos.md) | Estudo de NTFS, busca por conteúdo e outras fontes |
| [04 Testes e limites](docs/04-testes-e-limites.md) | O que foi testado, o que não foi e o que fica de fora |
| [Histórico](CHANGELOG.md) | O que mudou em cada versão |

## Licença

O projeto ainda não tem uma licença definida. Até lá, o código pode ser lido aqui, mas os direitos
de uso, cópia e distribuição continuam reservados.
