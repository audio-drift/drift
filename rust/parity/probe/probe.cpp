#include <QCoreApplication>
#include <QJsonDocument>
#include <QJsonObject>
#include <QJsonArray>
#include <QRegularExpression>
#include <cstdio>
static void p(const char *label, const QString &s) { printf("%s: [%s]\n", label, s.toUtf8().toHex(' ').constData()); }
int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    auto o = QJsonDocument::fromJson(QByteArray("{\"b\":1,\"a\":2,\"\xef\xbf\xbf\":3,\"\xf0\x9f\x98\x80\":4,\"a\":5}")).object();
    for (auto it = o.begin(); it != o.end(); ++it) printf("key %s=%g\n", it.key().toUtf8().toHex().constData(), it.value().toDouble());
    auto d = QJsonDocument::fromJson("{\"t\":\"x\\ud800y\"}");
    printf("lone surrogate null=%d\n", d.isNull()); p("lone", d.object().value("t").toString());
    auto d2 = QJsonDocument::fromJson("{\"t\":\"x\\udc00\\ud83dy\"}"); p("lone2", d2.object().value("t").toString());
    auto d3 = QJsonDocument::fromJson("{\"t\":\"a\xff" "b\"}"); printf("badutf8 null=%d\n", d3.isNull()); p("badutf8", d3.object().value("t").toString());
    for (const char *s : {" 5", "5 ", "+5", "-3", "", "abc", "5a", "0x10", "1e2", "\t7", "99999999999", "٣", "１"}) printf("toInt(%s)=%d\n", s, QString::fromUtf8(s).toInt());
    p("lower Σ", QString::fromUtf8("ΑΣ ΣΑ Σ").toLower()); p("lower İ", QString::fromUtf8("İ").toLower()); p("lower K", QString::fromUtf8("K").toLower());
    p("lower 𐐀", QString::fromUtf8("\xf0\x90\x90\x80").toLower());
    printf("ci ß/SS=%d strasse=%d Σς=%d σς=%d K=%d\n", QString::fromUtf8("ß").compare("SS", Qt::CaseInsensitive), QString::fromUtf8("STRASSE").compare(QString::fromUtf8("straße"), Qt::CaseInsensitive),
      QString::fromUtf8("Σ").compare(QString::fromUtf8("ς"), Qt::CaseInsensitive), QString::fromUtf8("σ").compare(QString::fromUtf8("ς"), Qt::CaseInsensitive), QString::fromUtf8("K").compare("k", Qt::CaseInsensitive));
    QRegularExpression re(R"(^drift://play/([A-Za-z0-9_-]{11})/?$)", QRegularExpression::CaseInsensitiveOption);
    p("link ſ", re.match(QString::fromUtf8("drift://play/ſſſſſſſſſſſ")).captured(1)); p("link K", re.match(QString::fromUtf8("drift://play/Kaaaaaaaaaa")).captured(1));
    p("link nl", re.match(QString::fromUtf8("drift://play/abcdefghijk\n")).captured(1));
    QRegularExpression tags(R"(\s*[\(\[][^\)\]]*[\)\]])"); p("tags nbsp", QString::fromUtf8("a (x)").remove(tags)); p("tags tab", QString::fromUtf8("a\t(x)").remove(tags));
    p("simplified", QString::fromUtf8(" a 　b c\x1f d​ ").simplified());
    p("section", QString::fromUtf8(" • a • b").section(QString::fromUtf8(" • "), 0, 0));
    auto n = QJsonDocument::fromJson("{\"a\":1e400,\"b\":-0,\"c\":123456789012345678901234567890,\"d\":9007199254740993,\"e\":2.2250738585072011e-308,\"f\":-9223372036854775809}").object();
    for (auto k : {"a","b","c","d","e","f"}) { double v = n.value(k).toDouble(); unsigned long long bits; memcpy(&bits,&v,8); printf("num %s=%.17g %016llx null=%d\n", k, v, bits, n.value(k).isNull()); }
    printf("trailing garbage null=%d\n", QJsonDocument::fromJson("{} x").isNull());
    printf("bom null=%d\n", QJsonDocument::fromJson("\xef\xbb\xbf{\"a\":1}").isNull());
    printf("array top obj empty=%d\n", QJsonDocument::fromJson("[1]").object().isEmpty());
    printf("trailing comma null=%d\n", QJsonDocument::fromJson("{\"a\":1,}").isNull());
    printf("nul in string len=%d\n", (int)QJsonDocument::fromJson("{\"a\":\"x\\u0000y\"}").object().value("a").toString().size());
    printf("depth ok=%d\n", !QJsonDocument::fromJson(QByteArray(2000,'[') + QByteArray(2000,']')).isNull());
}
