"""Produit les icones Hugeicons de assets/icones, calees sur les pixels.

Hugeicons est dessine sur une grille de 24. Reduit a 18 px, ses traits tombent entre deux
pixels et paraissent flous. Chaque trait droit et chaque bord de courbe est donc pose sur la
grille (centre a n+0,25 ou n+0,75, pour un trait de 1,5), comme on ajuste une police ; le
reste de l'icone suit par interpolation.

Usage, depuis la racine du depot : python scripts/icones.py
"""
import io, re, tarfile, urllib.request

ARCHIVE = "https://registry.npmjs.org/@hugeicons/core-free-icons/-/core-free-icons-4.5.1.tgz"
SORTIE = "assets/icones/"
ICONES = dict(l.split("=") for l in """aff-deux=Layout2Column aff-ensemble=GridView aff-livre=BookOpen01 aff-page=File02 ajouter=PlusSign apparence=Sun03
bas=ArrowDown01 haut=ArrowUp01 chevron-b=ArrowDown01 gauche=ArrowLeft01 droite=ArrowRight01 citation=QuoteUp coche=Tick02 commentaire=CommentAdd01
copier=Copy01 croix=Cancel01 dossier-plus=FolderAdd fichier=File02 fichier-plus=FileAdd general=PreferenceHorizontal info=InformationCircle lecture=BookOpen01
memoire=Chip menu=Menu01 moins=MinusSign palette=PaintBoard plus=PlusSign recherche=Search01 reglages=Settings01 retour=ArrowLeft02 supprimer=Delete02
traduire=Translate barre=SidebarLeft nuage=CloudDownload accueil=Home01 modifier=Edit03 imprimer=Printer cadenas=SquareLock02 annuler=Undo02 pointeur=Cursor01 stylo=Pen02 fleche=ArrowUpRight01
cadre=Square texte=TextFont signature=Signature comparer=LayoutTwoColumn lier=Link01 maj=CircleArrowUp01""".split())
K = 18 / 24


def chemin(d):
    """Trace en segments absolus : M, L, C, Z."""
    t = re.findall(r"[MLHVCZ]|-?\d*\.?\d+(?:e-?\d+)?", d)
    assert not re.search(r"[mlhvcsqtazSQTA]", d), "commande non prevue : " + d
    i, p, tous, cur, c = 0, (0, 0), [], [], None
    while i < len(t):
        if t[i].isalpha():
            c = t[i]
            i += 1
        n = {"M": 2, "L": 2, "H": 1, "V": 1, "C": 6, "Z": 0}[c]
        v = [float(x) for x in t[i:i + n]]
        i += n
        if c == "M":
            if cur: tous.append(cur)
            p = tuple(v)
            cur, c = [("M", p)], "L"
        elif c in "LHV":
            p = tuple(v) if c == "L" else (v[0], p[1]) if c == "H" else (p[0], v[0])
            cur.append(("L", p))
        elif c == "C":
            p = (v[4], v[5])
            cur.append(("C", (v[0], v[1]), (v[2], v[3]), p))
        else:
            cur.append(("Z",))
            p = cur[0][1]
            if i < len(t) and t[i] != "M":
                tous.append(cur)
                cur = [("M", p)]
    return tous + ([cur] if cur else [])


def cercle(x, y, r):
    k = r * .5523
    return [[("M", (x - r, y)), ("C", (x - r, y - k), (x - k, y - r), (x, y - r)), ("C", (x + k, y - r), (x + r, y - k), (x + r, y)),
             ("C", (x + r, y + k), (x + k, y + r), (x, y + r)), ("C", (x - k, y + r), (x - r, y + k), (x - r, y)), ("Z",)]]


def troncons(s):
    p, v = None, []
    for e in s:
        if e[0] == "M":
            p = e[1]
        elif e[0] == "L":
            v.append((p, e[1]))
            p = e[1]
        elif e[0] == "C":
            a, b, c, d = p, *e[1:]
            q = [tuple((1 - t) ** 3 * a[k] + 3 * (1 - t) ** 2 * t * b[k] + 3 * (1 - t) * t * t * c[k] + t ** 3 * d[k] for k in (0, 1)) for t in (j / 16 for j in range(17))]
            v += zip(q, q[1:])
            p = d
        else:
            v.append((p, s[0][1]))
    return v


def ajustement(traces, axe):
    """Fonction qui place les coordonnees d'un axe : les reperes sur la grille, le reste entre eux."""
    v = []
    for s in traces:
        for a, b in troncons(s):
            if abs(a[axe] - b[axe]) < .12 * abs(a[1 - axe] - b[1 - axe]) + 1e-6:
                v.append(((a[axe] + b[axe]) / 2, abs(a[1 - axe] - b[1 - axe])))
    v.sort()
    g = []
    for x, l in v:
        if g and x - g[-1][0] < .45:
            m, w = g[-1]
            g[-1] = ((m * w + x * l) / (w + l) if w + l else m, w + l)
        else:
            g.append((x, l))
    r = []
    for x, l in g:
        if l >= 1.4:
            u = round((x * K - .25) * 2) / 2 + .25
            r.append((x, max(u, r[-1][1] + .5) if r else u))
    if not r:
        return lambda x: x * K

    def f(x):
        if x <= r[0][0]: return x * K + r[0][1] - r[0][0] * K
        for (a, u), (b, w) in zip(r, r[1:]):
            if x <= b: return u + (w - u) * (x - a) / (b - a)
        return x * K + r[-1][1] - r[-1][0] * K
    return f


def caler(traces):
    fx, fy = ajustement(traces, 0), ajustement(traces, 1)
    n = lambda v: f"{v:.3f}".rstrip("0").rstrip(".")
    pt = lambda p: n(fx(p[0])) + " " + n(fy(p[1]))
    return "\n".join('  <path d="' + "".join(e[0] + " ".join(map(pt, e[1:])) for e in s) + '" />' for s in traces)


with tarfile.open(fileobj=io.BytesIO(urllib.request.urlopen(ARCHIVE, timeout=120).read())) as a:
    for nom, source in ICONES.items():
        js = a.extractfile(f"package/dist/esm/{source}Icon.js").read().decode()
        traces = []
        for balise, attrs in re.findall(r'\["(\w+)", \{ (.*?) \}\]', js):
            at = dict(re.findall(r'(\w+): "([^"]*)"', attrs))
            traces += chemin(at["d"]) if balise == "path" else cercle(float(at["cx"]), float(at["cy"]), float(at["r"]))
        with open(SORTIE + nom + ".svg", "w", encoding="utf-8", newline="\n") as f:
            f.write(f'<!-- Hugeicons Free "{source}" (MIT, voir LICENCE-hugeicons.txt), calee sur les pixels par scripts/icones.py -->\n'
                    '<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">\n'
                    + caler(traces) + "\n</svg>\n")
print(len(ICONES), "icones")
