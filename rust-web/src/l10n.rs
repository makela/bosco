//! The site's texts in Finnish, English and French, as in the IHP app's
//! `Application/Localization.hs`, which they were generated from. Each
//! instance serves one language, `APP_LOCALE`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    Fi,
    En,
    Fr,
}

impl Locale {
    /// From `APP_LOCALE`: fi, en or fr, Finnish when unset or empty
    pub fn parse(code: &str) -> Result<Self, String> {
        match code {
            "" | "fi" => Ok(Self::Fi),
            "en" => Ok(Self::En),
            "fr" => Ok(Self::Fr),
            other => Err(format!(
                "APP_LOCALE should be one of fi, en, fr, got {other}"
            )),
        }
    }

    /// For the html lang attribute
    pub fn code(self) -> &'static str {
        match self {
            Self::Fi => "fi",
            Self::En => "en",
            Self::Fr => "fr",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    BillingName,
    CheckOrderAndResubmit,
    City,
    /// The demo banner's invitation to the admin: the text before the
    /// link, the link's and the text after it
    DemoAdminAfter,
    DemoAdminBefore,
    DemoAdminLink,
    DemoBanner,
    DemoDoNotPay,
    DemoNoEmail,
    DetailsSaved,
    Email,
    FieldRequired,
    FillOrder,
    FirstName,
    InvalidEmail,
    InvalidPhone,
    InvalidPostalCode,
    Invoice,
    InvoiceCancelled,
    InvoicePaid,
    LastName,
    LeaveEmpty,
    NewsletterOptIn,
    NoLongerAvailable,
    NoProductsSelected,
    OrderForm,
    OrderingClosed,
    OrderingNotOpen,
    OrderSent,
    PageNotFound,
    PageNotFoundTitle,
    PaymentInstructions,
    PaymentSentToEmail,
    Phone,
    PickupPoint,
    PickupPointQuestion,
    PickupPointRequired,
    PickupPointsChanged,
    Pieces,
    PostalCode,
    PrivacyNote,
    PrivacyNotice,
    PrivacyUpdated,
    SiteDescription,
    SiteTitle,
    StreetAddress,
    Submit,
    Subscribe,
    SubscribeToNewsLetter,
    Total,
    Unsubscribe,
    UnsubscribeButton,
    Unsubscribed,
    UnsubscribeHelp,
    NewsletterCheckEmail,
    NewsletterConfirm,
    NewsletterConfirmHelp,
    NewsletterConfirmButton,
    NewsletterConfirmed,
    NewsletterLinkExpired,
    NewsletterEmailSubject,
    NewsletterEmailIntro,
    NewsletterEmailIgnore,
    NewsletterLeaveHelp,
    NewsletterReason,
    NewsletterOrderReason,
}

impl Text {
    pub fn text(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (Text::Submit, Locale::Fi) => "Tilaa",
            (Text::Submit, Locale::En) => "Order",
            (Text::Submit, Locale::Fr) => "Commander",
            (Text::OrderForm, Locale::Fi) => "Tilauslomake",
            (Text::OrderForm, Locale::En) => "Order form",
            (Text::OrderForm, Locale::Fr) => "Bon de commande",
            (Text::FirstName, Locale::Fi) => "Etunimi",
            (Text::FirstName, Locale::En) => "First name",
            (Text::FirstName, Locale::Fr) => "Prénom",
            (Text::LastName, Locale::Fi) => "Sukunimi",
            (Text::LastName, Locale::En) => "Last name",
            (Text::LastName, Locale::Fr) => "Nom",
            (Text::BillingName, Locale::Fi) => "Nimi laskulle / Yrityksen nimi",
            (Text::BillingName, Locale::En) => "Name on the invoice / Company name",
            (Text::BillingName, Locale::Fr) => "Nom sur la facture / Nom de l'entreprise",
            (Text::Email, Locale::Fi) => "Sähköposti",
            (Text::Email, Locale::En) => "Email",
            (Text::Email, Locale::Fr) => "E-mail",
            (Text::Phone, Locale::Fi) => "Puhelinnumero",
            (Text::Phone, Locale::En) => "Phone",
            (Text::Phone, Locale::Fr) => "Téléphone",
            (Text::StreetAddress, Locale::Fi) => "Katuosoite",
            (Text::StreetAddress, Locale::En) => "Street address",
            (Text::StreetAddress, Locale::Fr) => "Adresse",
            (Text::PostalCode, Locale::Fi) => "Postinumero",
            (Text::PostalCode, Locale::En) => "Postal code",
            (Text::PostalCode, Locale::Fr) => "Code postal",
            (Text::City, Locale::Fi) => "Postitoimipaikka",
            (Text::City, Locale::En) => "City",
            (Text::City, Locale::Fr) => "Ville",
            (Text::PickupPoint, Locale::Fi) => "Noutopaikka",
            (Text::PickupPoint, Locale::En) => "Pickup point",
            (Text::PickupPoint, Locale::Fr) => "Point de retrait",
            (Text::PickupPointQuestion, Locale::Fi) => "Mistä noudat tilauksesi?",
            (Text::PickupPointQuestion, Locale::En) => "Where will you collect your order?",
            (Text::PickupPointQuestion, Locale::Fr) => "Où retirerez-vous votre commande\u{a0}?",
            (Text::PickupPointRequired, Locale::Fi) => "Valitse noutopaikka.",
            (Text::PickupPointRequired, Locale::En) => "Please choose a pickup point.",
            (Text::PickupPointRequired, Locale::Fr) => "Veuillez choisir un point de retrait.",
            (Text::PickupPointsChanged, Locale::Fi) => {
                "Noutopaikat ovat muuttuneet. Tarkista noutopaikka ja lähetä tilaus uudelleen."
            }
            (Text::PickupPointsChanged, Locale::En) => {
                "The pickup points have changed. Please check yours and send the order again."
            }
            (Text::PickupPointsChanged, Locale::Fr) => {
                "Les points de retrait ont changé. Veuillez vérifier le vôtre et envoyer à nouveau la commande."
            }
            (Text::Subscribe, Locale::Fi) => "Tilaa",
            (Text::Subscribe, Locale::En) => "Subscribe",
            (Text::Subscribe, Locale::Fr) => "S'abonner",
            (Text::SubscribeToNewsLetter, Locale::Fi) => "Tilaa uutiskirje",
            (Text::SubscribeToNewsLetter, Locale::En) => "Subscribe to news letter",
            (Text::SubscribeToNewsLetter, Locale::Fr) => "S'abonner à la newsletter",
            (Text::FillOrder, Locale::Fi) => "Täytä tilaus",
            (Text::FillOrder, Locale::En) => "Make a new order",
            (Text::FillOrder, Locale::Fr) => "Passer une commande",
            (Text::Invoice, Locale::Fi) => "Lasku",
            (Text::Invoice, Locale::En) => "Invoice",
            (Text::Invoice, Locale::Fr) => "Facture",
            (Text::Total, Locale::Fi) => "Yhteensä",
            (Text::Total, Locale::En) => "Total",
            (Text::Total, Locale::Fr) => "Total",
            (Text::PaymentInstructions, Locale::Fi) => "Maksuohjeet",
            (Text::PaymentInstructions, Locale::En) => "Payment instructions",
            (Text::PaymentInstructions, Locale::Fr) => "Instructions de paiement",
            (Text::PaymentSentToEmail, Locale::Fi) => "Lasku on lähetetty myös sähköpostiinne.",
            (Text::PaymentSentToEmail, Locale::En) => {
                "The invoice has been sent to your email as well."
            }
            (Text::PaymentSentToEmail, Locale::Fr) => {
                "La facture vous a également été envoyée par e-mail."
            }
            (Text::NoLongerAvailable, Locale::Fi) => {
                "Tilausta ei lähetetty, koska nämä tuotteet eivät ole enää tilattavissa:"
            }
            (Text::NoLongerAvailable, Locale::En) => {
                "Your order was not sent because these products are no longer available:"
            }
            (Text::NoLongerAvailable, Locale::Fr) => {
                "Votre commande n'a pas été envoyée, car ces produits ne sont plus disponibles\u{a0}:"
            }
            (Text::CheckOrderAndResubmit, Locale::Fi) => {
                "Ne on poistettu lomakkeelta. Tarkista tilauksesi ja lähetä se uudelleen."
            }
            (Text::CheckOrderAndResubmit, Locale::En) => {
                "They have been removed from the form. Please check your order and send it again."
            }
            (Text::CheckOrderAndResubmit, Locale::Fr) => {
                "Ils ont été retirés du formulaire. Veuillez vérifier votre commande et l'envoyer à nouveau."
            }
            (Text::OrderingClosed, Locale::Fi) => {
                "Tilaustasi ei lähetetty, koska tilaukset on suljettu."
            }
            (Text::OrderingClosed, Locale::En) => {
                "Your order was not sent because ordering has closed."
            }
            (Text::OrderingClosed, Locale::Fr) => {
                "Votre commande n'a pas été envoyée, car les commandes sont closes."
            }
            (Text::OrderingNotOpen, Locale::Fi) => "Tilaaminen ei ole tällä hetkellä mahdollista.",
            (Text::OrderingNotOpen, Locale::En) => "Ordering is not open at the moment.",
            (Text::OrderingNotOpen, Locale::Fr) => {
                "Il n'est pas possible de commander pour le moment."
            }
            (Text::NoProductsSelected, Locale::Fi) => "Valitse vähintään yksi tuote.",
            (Text::NoProductsSelected, Locale::En) => "Please choose at least one product.",
            (Text::NoProductsSelected, Locale::Fr) => "Veuillez choisir au moins un produit.",
            (Text::InvoiceCancelled, Locale::Fi) => "Lasku on mitätöity.",
            (Text::InvoiceCancelled, Locale::En) => "This invoice has been cancelled.",
            (Text::InvoiceCancelled, Locale::Fr) => "Cette facture a été annulée.",
            (Text::InvoicePaid, Locale::Fi) => "Lasku on maksettu.",
            (Text::InvoicePaid, Locale::En) => "This invoice has been paid.",
            (Text::InvoicePaid, Locale::Fr) => "Cette facture a été payée.",
            (Text::OrderSent, Locale::Fi) => "Tilaus lähetetty",
            (Text::OrderSent, Locale::En) => "Order sent",
            (Text::OrderSent, Locale::Fr) => "Commande envoyée",
            (Text::DetailsSaved, Locale::Fi) => "Tiedot tallennettu",
            (Text::DetailsSaved, Locale::En) => "Details saved",
            (Text::DetailsSaved, Locale::Fr) => "Informations enregistrées",
            (Text::LeaveEmpty, Locale::Fi) => "Jätä tämä tyhjäksi",
            (Text::LeaveEmpty, Locale::En) => "Leave this empty",
            (Text::LeaveEmpty, Locale::Fr) => "Laissez ce champ vide",
            (Text::FieldRequired, Locale::Fi) => "Tämä kenttä vaaditaan",
            (Text::FieldRequired, Locale::En) => "This field is required",
            (Text::FieldRequired, Locale::Fr) => "Ce champ est obligatoire",
            (Text::InvalidEmail, Locale::Fi) => "Sähköposti on virheellinen",
            (Text::InvalidEmail, Locale::En) => "Invalid email address",
            (Text::InvalidEmail, Locale::Fr) => "Adresse e-mail invalide",
            (Text::InvalidPhone, Locale::Fi) => "Puhelinnumero on virheellinen",
            (Text::InvalidPhone, Locale::En) => "Invalid phone number",
            (Text::InvalidPhone, Locale::Fr) => "Numéro de téléphone invalide",
            (Text::InvalidPostalCode, Locale::Fi) => "Postinumerossa on viisi numeroa",
            (Text::InvalidPostalCode, Locale::En) => "A postal code has five digits",
            (Text::InvalidPostalCode, Locale::Fr) => "Un code postal a cinq chiffres",
            (Text::Pieces, Locale::Fi) => "kpl",
            (Text::Pieces, Locale::En) => "pcs",
            (Text::Pieces, Locale::Fr) => "pcs",
            (Text::SiteTitle, Locale::Fi) => "Bosco Falconeria Öljytilaus",
            (Text::SiteTitle, Locale::En) => "Bosco Falconeria Olive Oil Order",
            (Text::SiteTitle, Locale::Fr) => "Bosco Falconeria – Commande d'huile d'olive",
            (Text::SiteDescription, Locale::Fi) => "Bosco Falconerian öljytilauslomake",
            (Text::SiteDescription, Locale::En) => "Bosco Falconeria olive oil order form",
            (Text::SiteDescription, Locale::Fr) => {
                "Bon de commande d'huile d'olive Bosco Falconeria"
            }
            (Text::DemoAdminBefore, Locale::Fi) => "Kokeile myös ",
            (Text::DemoAdminLink, Locale::Fi) => "hallintaa",
            (Text::DemoAdminAfter, Locale::Fi) => {
                ": kirjaudu yhdellä napsautuksella ylläpitäjänä, jakelijana tai markkinoijana."
            }
            (Text::DemoAdminBefore, Locale::En) => "Try the ",
            (Text::DemoAdminLink, Locale::En) => "admin",
            (Text::DemoAdminAfter, Locale::En) => {
                " too: log in with one click as an admin, a delivery person or a promoter."
            }
            (Text::DemoAdminBefore, Locale::Fr) => "Essayez aussi l'",
            (Text::DemoAdminLink, Locale::Fr) => "administration",
            (Text::DemoAdminAfter, Locale::Fr) => {
                "\u{a0}: connectez-vous en un clic comme administrateur, livreur ou promoteur."
            }
            (Text::DemoBanner, Locale::Fi) => {
                "Tämä on esittelyversio. Tilaukset eivät ole oikeita, eikä mitään toimiteta tai laskuteta. Käytä keksittyjä tietoja: kaikki esittelyn käyttäjät näkevät ne, kunnes tiedot palautetaan yöllä."
            }
            (Text::DemoBanner, Locale::En) => {
                "This is a demo. Orders are not real, and nothing will be shipped or billed. Please use made-up details: everyone trying the demo sees them until it is reset at night."
            }
            (Text::DemoBanner, Locale::Fr) => {
                "Ceci est une démo. Les commandes ne sont pas réelles\u{a0}: rien ne sera livré ni facturé. Utilisez des coordonnées fictives\u{a0}: tous les visiteurs de la démo les voient jusqu'à sa remise à zéro la nuit."
            }
            (Text::DemoDoNotPay, Locale::Fi) => "Esittelylasku – älä maksa.",
            (Text::DemoDoNotPay, Locale::En) => "Demo invoice – do not pay.",
            (Text::DemoDoNotPay, Locale::Fr) => "Facture de démonstration – ne pas payer.",
            (Text::DemoNoEmail, Locale::Fi) => "Esittelyversio ei lähetä laskua sähköpostiin.",
            (Text::DemoNoEmail, Locale::En) => "The demo does not send the invoice to your email.",
            (Text::DemoNoEmail, Locale::Fr) => "La démo n'envoie pas la facture par e-mail.",
            (Text::NewsletterOptIn, Locale::Fi) => {
                "Haluan Bosco Falconerian uutiskirjeen sähköpostiini. Tilauksen voi perua milloin tahansa."
            }
            (Text::NewsletterOptIn, Locale::En) => {
                "Send me Bosco Falconeria's newsletter by email. You can unsubscribe at any time."
            }
            (Text::NewsletterOptIn, Locale::Fr) => {
                "Je souhaite recevoir la newsletter de Bosco Falconeria par e-mail. Je peux me désabonner à tout moment."
            }
            (Text::Unsubscribe, Locale::Fi) => "Peru uutiskirjeen tilaus",
            (Text::Unsubscribe, Locale::En) => "Unsubscribe from the newsletter",
            (Text::Unsubscribe, Locale::Fr) => "Se désabonner de la newsletter",
            (Text::UnsubscribeButton, Locale::Fi) => "Peru tilaus",
            (Text::UnsubscribeButton, Locale::En) => "Unsubscribe",
            (Text::UnsubscribeButton, Locale::Fr) => "Se désabonner",
            (Text::UnsubscribeHelp, Locale::Fi) => {
                "Kirjoita sähköpostiosoite, johon uutiskirje tulee, niin emme lähetä sitä sinne enää."
            }
            (Text::UnsubscribeHelp, Locale::En) => {
                "Enter the email address the newsletter comes to, and we won't send it there any more."
            }
            (Text::UnsubscribeHelp, Locale::Fr) => {
                "Saisissez l'adresse e-mail à laquelle vous recevez la newsletter\u{a0}: nous ne l'y enverrons plus."
            }
            (Text::NewsletterCheckEmail, Locale::Fi) => {
                "Lähetimme sähköpostin: vahvista uutiskirjeen tilaus sen linkillä."
            }
            (Text::NewsletterCheckEmail, Locale::En) => {
                "We sent you an email: confirm the newsletter with its link."
            }
            (Text::NewsletterCheckEmail, Locale::Fr) => {
                "Nous vous avons envoyé un e-mail\u{a0}: confirmez l'inscription à la newsletter avec son lien."
            }
            (Text::NewsletterConfirm, Locale::Fi) => "Vahvista uutiskirjeen tilaus",
            (Text::NewsletterConfirm, Locale::En) => "Confirm the newsletter",
            (Text::NewsletterConfirm, Locale::Fr) => "Confirmer l'inscription à la newsletter",
            (Text::NewsletterConfirmHelp, Locale::Fi) => {
                "Uutiskirje lähetetään osoitteeseen, jonka vahvistat tästä."
            }
            (Text::NewsletterConfirmHelp, Locale::En) => {
                "The newsletter will be sent to the address you confirm here."
            }
            (Text::NewsletterConfirmHelp, Locale::Fr) => {
                "La newsletter sera envoyée à l'adresse que vous confirmez ici."
            }
            (Text::NewsletterConfirmButton, Locale::Fi) => "Vahvista tilaus",
            (Text::NewsletterConfirmButton, Locale::En) => "Confirm",
            (Text::NewsletterConfirmButton, Locale::Fr) => "Confirmer",
            (Text::NewsletterConfirmed, Locale::Fi) => "Uutiskirjeen tilaus on vahvistettu.",
            (Text::NewsletterConfirmed, Locale::En) => "Your newsletter subscription is confirmed.",
            (Text::NewsletterConfirmed, Locale::Fr) => {
                "Votre inscription à la newsletter est confirmée."
            }
            (Text::NewsletterLinkExpired, Locale::Fi) => {
                "Vahvistuslinkki on vanhentunut tai jo käytetty. Tilaa uutiskirje uudestaan."
            }
            (Text::NewsletterLinkExpired, Locale::En) => {
                "The confirmation link has expired or was already used. Please sign up again."
            }
            (Text::NewsletterLinkExpired, Locale::Fr) => {
                "Le lien de confirmation a expiré ou a déjà été utilisé. Inscrivez-vous à nouveau."
            }
            (Text::NewsletterEmailSubject, Locale::Fi) => "Vahvista uutiskirjeen tilaus",
            (Text::NewsletterEmailSubject, Locale::En) => "Confirm the newsletter",
            (Text::NewsletterEmailSubject, Locale::Fr) => "Confirmez l'inscription à la newsletter",
            (Text::NewsletterEmailIntro, Locale::Fi) => {
                "Vahvista Bosco Falconerian uutiskirjeen tilaus tästä linkistä viikon kuluessa:"
            }
            (Text::NewsletterEmailIntro, Locale::En) => {
                "Confirm Bosco Falconeria's newsletter with this link within a week:"
            }
            (Text::NewsletterEmailIntro, Locale::Fr) => {
                "Confirmez l'inscription à la newsletter de Bosco Falconeria avec ce lien dans la semaine\u{a0}:"
            }
            (Text::NewsletterLeaveHelp, Locale::Fi) => {
                "Emme lähetä uutiskirjettä enää sinulle, kun painat nappia."
            }
            (Text::NewsletterLeaveHelp, Locale::En) => {
                "Press the button, and we won't send you the newsletter any more."
            }
            (Text::NewsletterLeaveHelp, Locale::Fr) => {
                "Appuyez sur le bouton et nous ne vous enverrons plus la newsletter."
            }
            (Text::NewsletterReason, Locale::Fi) => {
                "Saat tämän viestin, koska olet Bosco Falconerian uutiskirjeen tilaaja."
            }
            (Text::NewsletterReason, Locale::En) => {
                "You get this email because you are on Bosco Falconeria's newsletter."
            }
            (Text::NewsletterReason, Locale::Fr) => {
                "Vous recevez cet e-mail car vous êtes inscrit à la newsletter de Bosco Falconeria."
            }
            (Text::NewsletterOrderReason, Locale::Fi) => {
                "Saat tämän viestin, koska olet tilannut Bosco Falconerialta."
            }
            (Text::NewsletterOrderReason, Locale::En) => {
                "You get this email because you have ordered from Bosco Falconeria."
            }
            (Text::NewsletterOrderReason, Locale::Fr) => {
                "Vous recevez cet e-mail car vous avez commandé chez Bosco Falconeria."
            }
            (Text::NewsletterEmailIgnore, Locale::Fi) => {
                "Jos et tilannut uutiskirjettä, voit jättää tämän viestin huomiotta: osoitettasi ei lisätä."
            }
            (Text::NewsletterEmailIgnore, Locale::En) => {
                "If you didn't sign up, you can ignore this email: your address won't be added."
            }
            (Text::NewsletterEmailIgnore, Locale::Fr) => {
                "Si vous ne vous êtes pas inscrit, ignorez cet e-mail\u{a0}: votre adresse ne sera pas ajoutée."
            }
            (Text::Unsubscribed, Locale::Fi) => {
                "Uutiskirjettä ei enää lähetetä tähän osoitteeseen."
            }
            (Text::Unsubscribed, Locale::En) => {
                "The newsletter will no longer be sent to that address."
            }
            (Text::Unsubscribed, Locale::Fr) => {
                "La newsletter ne sera plus envoyée à cette adresse."
            }
            (Text::PrivacyNotice, Locale::Fi) => "Tietosuojaseloste",
            (Text::PrivacyNotice, Locale::En) => "Privacy notice",
            (Text::PrivacyNotice, Locale::Fr) => "Politique de confidentialité",
            (Text::PrivacyNote, Locale::Fi) => "Miten käsittelemme tietojasi:",
            (Text::PrivacyNote, Locale::En) => "How we handle your details:",
            (Text::PrivacyNote, Locale::Fr) => "Comment nous traitons vos données\u{a0}:",
            (Text::PrivacyUpdated, Locale::Fi) => "Päivitetty",
            (Text::PrivacyUpdated, Locale::En) => "Updated",
            (Text::PrivacyUpdated, Locale::Fr) => "Mis à jour le",
            (Text::PageNotFoundTitle, Locale::Fi) => "Sivua ei löytynyt",
            (Text::PageNotFoundTitle, Locale::En) => "Page not found",
            (Text::PageNotFoundTitle, Locale::Fr) => "Page introuvable",
            (Text::PageNotFound, Locale::Fi) => {
                "Sivua ei löytynyt tai se ei ole juuri nyt käytettävissä."
            }
            (Text::PageNotFound, Locale::En) => {
                "The page was not found, or it is not available right now."
            }
            (Text::PageNotFound, Locale::Fr) => {
                "Cette page est introuvable ou n'est pas disponible pour le moment."
            }
        }
    }
}
