# Tools the assistant runs in a container with no network: Word, slides,
# diagrams and previews. Built on this computer from Settings → Files.
FROM golang:1.25-trixie AS d2
RUN CGO_ENABLED=0 go install oss.terrastruct.com/d2@v0.7.2

FROM python:3.14-slim-trixie
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl librsvg2-bin \
      libreoffice-writer-nogui libreoffice-impress-nogui fonts-noto-core fonts-dejavu-core \
 && rm -rf /var/lib/apt/lists/*
RUN arch="$(dpkg --print-architecture)" \
 && case "$arch" in \
      amd64) sum=dedb81f20345b76d7168ba551d90abceb707977fece789a79874094fe3833915 ;; \
      arm64) sum=3e8e676a641ff752284d474951fe7a7f4a08c04cb3915fe0b20049c1be27f6c4 ;; \
      *) echo "unsupported: $arch"; exit 1 ;; \
    esac \
 && curl -fsSL -o /tmp/pandoc.deb "https://github.com/jgm/pandoc/releases/download/3.14/pandoc-3.14-1-$arch.deb" \
 && echo "$sum  /tmp/pandoc.deb" | sha256sum -c - \
 && dpkg -i /tmp/pandoc.deb && rm /tmp/pandoc.deb
RUN pip install --no-cache-dir python-pptx==1.0.2 lxml==6.2.1
COPY --from=d2 /go/bin/d2 /usr/local/bin/d2
COPY astryn_slides.py /opt/astryn/astryn_slides.py
ENV PYTHONPATH=/opt/astryn PYTHONDONTWRITEBYTECODE=1
USER 10001:10001
WORKDIR /work
